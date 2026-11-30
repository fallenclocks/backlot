use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use backlot_bridge::{hash_canonical_str, write_file_atomic_with_backup, RegionId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_CHRONICLE_ENTRIES: usize = 256;
pub const CHRONICLE_SCHEMA_VERSION: u32 = 1;
pub const CHRONICLE_MAGIC: &str = "BLCHR1";
pub const MAX_CHRONICLE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum ChronicleError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("chronicle file exceeds max size ({MAX_CHRONICLE_BYTES} bytes)")]
    Oversized,
    #[error("invalid chronicle magic `{0}`")]
    InvalidMagic(String),
    #[error("unsupported chronicle schema_version {0}")]
    UnsupportedVersion(u32),
    #[error("chronicle checksum mismatch (expected 0x{expected:016x}, got 0x{actual:016x})")]
    ChecksumMismatch { expected: u64, actual: u64 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RumorEvent {
    pub id: u64,
    pub region_id: RegionId,
    pub region_name: String,
    pub subject_seed: Option<u64>,
    pub anonymous_masked: bool,
    pub tag: String,
    pub severity: f32,
    pub created_time_sec: f64,
    pub ttl_sec: f64,
    pub spread_hops: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionReputation {
    pub region_id: RegionId,
    pub region_name: String,
    pub heat: f32,
    pub goodwill: f32,
    pub rumor_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldChronicle {
    next_rumor_id: u64,
    neighbors: BTreeMap<RegionId, Vec<String>>,
    regions: BTreeMap<RegionId, RegionReputation>,
    rumors: Vec<RumorEvent>,
}

impl WorldChronicle {
    pub fn register_region(&mut self, name: &str, neighbor_names: &[&str]) -> RegionId {
        let id = hash_canonical_str(name);
        self.regions.entry(id).or_insert_with(|| RegionReputation {
            region_id: id,
            region_name: name.to_string(),
            heat: 0.0,
            goodwill: 0.0,
            rumor_count: 0,
        });
        let entry = self.neighbors.entry(id).or_default();
        for &n in neighbor_names {
            let n_str = n.to_string();
            if !entry.contains(&n_str) {
                entry.push(n_str);
            }
            let n_id = hash_canonical_str(n);
            self.regions.entry(n_id).or_insert_with(|| RegionReputation {
                region_id: n_id,
                region_name: n.to_string(),
                heat: 0.0,
                goodwill: 0.0,
                rumor_count: 0,
            });
        }
        id
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_witnessed_event(
        &mut self,
        region_name: &str,
        subject_seed: u64,
        subject_masked: bool,
        tag: &str,
        severity: f32,
        sim_time_sec: f64,
        ttl_sec: f64,
    ) -> u64 {
        let region_id = self.register_region(region_name, &[]);
        self.next_rumor_id = self.next_rumor_id.saturating_add(1);
        let id = self.next_rumor_id;
        let clamped_sev = if severity.is_finite() {
            severity.clamp(0.0, 1.0)
        } else {
            0.25
        };

        let event = RumorEvent {
            id,
            region_id,
            region_name: region_name.to_string(),
            subject_seed: (!subject_masked).then_some(subject_seed),
            anonymous_masked: subject_masked,
            tag: tag.to_string(),
            severity: clamped_sev,
            created_time_sec: sim_time_sec,
            ttl_sec: ttl_sec.max(1.0),
            spread_hops: 0,
        };
        self.push_rumor(event);

        if let Some(rep) = self.regions.get_mut(&region_id) {
            let heat_gain = if subject_masked {
                clamped_sev * 0.35
            } else {
                clamped_sev * 0.65
            };
            rep.heat = (rep.heat + heat_gain).clamp(0.0, 1.0);
        }
        self.recompute_rumor_counts();
        id
    }

    pub fn record_goodwill(&mut self, region_name: &str, delta: f32) {
        let region_id = self.register_region(region_name, &[]);
        if let Some(rep) = self.regions.get_mut(&region_id) {
            let d = if delta.is_finite() { delta } else { 0.0 };
            rep.goodwill = (rep.goodwill + d).clamp(-1.0, 1.0);
        }
    }

    /// Expire old rumors, propagate high-severity rumors to neighboring regions, and decay regional heat.
    pub fn propagate_and_decay(&mut self, sim_time_sec: f64, dt_sec: f32) {
        self.rumors
            .retain(|r| sim_time_sec < r.created_time_sec + r.ttl_sec);

        let mut existing_keys: BTreeSet<(RegionId, String, u8)> = self
            .rumors
            .iter()
            .map(|r| (r.region_id, r.tag.clone(), r.spread_hops))
            .collect();

        let mut to_add = Vec::new();
        for r in &self.rumors {
            if r.severity < 0.50 || r.spread_hops >= 2 {
                continue;
            }
            if let Some(neighs) = self.neighbors.get(&r.region_id) {
                for n_name in neighs {
                    let n_id = hash_canonical_str(n_name);
                    let next_hop = r.spread_hops + 1;
                    if existing_keys.contains(&(n_id, r.tag.clone(), next_hop))
                        || self
                            .rumors
                            .iter()
                            .any(|ex| ex.region_id == n_id && ex.tag == r.tag)
                    {
                        continue;
                    }
                    existing_keys.insert((n_id, r.tag.clone(), next_hop));
                    self.next_rumor_id = self.next_rumor_id.saturating_add(1);
                    to_add.push(RumorEvent {
                        id: self.next_rumor_id,
                        region_id: n_id,
                        region_name: n_name.clone(),
                        subject_seed: r.subject_seed,
                        anonymous_masked: r.anonymous_masked,
                        tag: r.tag.clone(),
                        severity: (r.severity * 0.55).clamp(0.0, 1.0),
                        created_time_sec: sim_time_sec,
                        ttl_sec: r.ttl_sec * 0.75,
                        spread_hops: next_hop,
                    });
                }
            }
        }

        for r in to_add {
            let rid = r.region_id;
            let sev = r.severity;
            self.push_rumor(r);
            if let Some(rep) = self.regions.get_mut(&rid) {
                rep.heat = (rep.heat + sev * 0.25).clamp(0.0, 1.0);
            }
        }

        let decay = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec * 0.005
        } else {
            0.0
        };
        for rep in self.regions.values_mut() {
            rep.heat = (rep.heat - decay).clamp(0.0, 1.0);
        }
        self.recompute_rumor_counts();
    }

    fn push_rumor(&mut self, rumor: RumorEvent) {
        if self.rumors.len() >= MAX_CHRONICLE_ENTRIES {
            self.rumors.remove(0);
        }
        self.rumors.push(rumor);
    }

    fn recompute_rumor_counts(&mut self) {
        for rep in self.regions.values_mut() {
            rep.rumor_count = 0;
        }
        for r in &self.rumors {
            if let Some(rep) = self.regions.get_mut(&r.region_id) {
                rep.rumor_count += 1;
            }
        }
    }

    pub fn region_reputation(&self, region_id: RegionId) -> Option<&RegionReputation> {
        self.regions.get(&region_id)
    }

    pub fn record_rumor_by_id(
        &mut self,
        region_id: RegionId,
        subject_seed: u64,
        tag: &str,
        severity: f32,
        sim_time_sec: f64,
        ttl_sec: f64,
    ) -> u64 {
        let region_name = self
            .regions
            .entry(region_id)
            .or_insert_with(|| RegionReputation {
                region_id,
                region_name: format!("region:{region_id:#x}"),
                heat: 0.0,
                goodwill: 0.0,
                rumor_count: 0,
            })
            .region_name
            .clone();
        self.next_rumor_id = self.next_rumor_id.saturating_add(1);
        let id = self.next_rumor_id;
        let clamped_sev = if severity.is_finite() {
            severity.clamp(0.0, 1.0)
        } else {
            0.25
        };
        let event = RumorEvent {
            id,
            region_id,
            region_name,
            subject_seed: (subject_seed != 0).then_some(subject_seed),
            anonymous_masked: false,
            tag: tag.to_string(),
            severity: clamped_sev,
            created_time_sec: sim_time_sec,
            ttl_sec: ttl_sec.max(1.0),
            spread_hops: 0,
        };
        self.push_rumor(event);
        if let Some(rep) = self.regions.get_mut(&region_id) {
            rep.heat = (rep.heat + clamped_sev * 0.65).clamp(0.0, 1.0);
        }
        self.recompute_rumor_counts();
        id
    }

    pub fn rumors(&self) -> &[RumorEvent] {
        &self.rumors
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChronicleEnvelope {
    pub magic: String,
    pub schema_version: u32,
    pub checksum: u64,
    pub chronicle: WorldChronicle,
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x00000100000001b3);
    }
    h
}

pub fn compute_chronicle_checksum(chronicle: &WorldChronicle) -> Result<u64, ChronicleError> {
    let bytes = serde_json::to_vec(chronicle)?;
    Ok(fnv1a_64(&bytes))
}

pub fn save_chronicle_atomic(
    path: &Path,
    chronicle: &WorldChronicle,
) -> Result<ChronicleEnvelope, ChronicleError> {
    let checksum = compute_chronicle_checksum(chronicle)?;
    let env = ChronicleEnvelope {
        magic: CHRONICLE_MAGIC.into(),
        schema_version: CHRONICLE_SCHEMA_VERSION,
        checksum,
        chronicle: chronicle.clone(),
    };
    let json = serde_json::to_vec_pretty(&env)?;
    write_file_atomic_with_backup(path, &json)?;
    Ok(env)
}

pub fn load_chronicle(path: &Path) -> Result<ChronicleEnvelope, ChronicleError> {
    let meta = std::fs::metadata(path)?;
    if meta.len() as usize > MAX_CHRONICLE_BYTES {
        return Err(ChronicleError::Oversized);
    }
    let bytes = std::fs::read(path)?;
    let env: ChronicleEnvelope = serde_json::from_slice(&bytes)?;
    if env.magic != CHRONICLE_MAGIC {
        return Err(ChronicleError::InvalidMagic(env.magic));
    }
    if env.schema_version != CHRONICLE_SCHEMA_VERSION {
        return Err(ChronicleError::UnsupportedVersion(env.schema_version));
    }
    let actual = compute_chronicle_checksum(&env.chronicle)?;
    if actual != env.checksum {
        return Err(ChronicleError::ChecksumMismatch {
            expected: env.checksum,
            actual,
        });
    }
    Ok(env)
}
