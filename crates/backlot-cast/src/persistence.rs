use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::Path,
};

use backlot_bridge::{
    backup_generation_path_for, write_file_atomic_with_rolling_backups,
    DEFAULT_ROLLING_BACKUP_GENERATIONS,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    profile::{ActorProfile, ProfileRegistry},
    quest::QuestRuntimeState,
};

pub const SIDECAR_MAGIC: &str = "GTASIM1";
pub const SIDECAR_SCHEMA_VERSION: u32 = 1;
/// Number of rolling `.simstate.bak*` generations retained for sidecar saves.
pub const DEFAULT_SIDECAR_BACKUP_GENERATIONS: usize = DEFAULT_ROLLING_BACKUP_GENERATIONS;
pub const MAX_SIDECAR_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_SIDECAR_PROFILES: usize = 16_384;
pub const MAX_PLUGIN_COSAVE_PLUGINS: usize = 64;
pub const MAX_PLUGIN_COSAVE_KEYS: usize = 256;
pub const MAX_PLUGIN_COSAVE_VAL_BYTES: usize = 4096;
pub const MAX_SIDECAR_QUESTS: usize = 256;
pub const MAX_SIDECAR_SCHEDULES: usize = 1024;

#[derive(Debug, Error)]
pub enum PersistenceError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid sidecar magic `{0}` (expected `{SIDECAR_MAGIC}`)")]
    InvalidMagic(String),
    #[error("unsupported sidecar schema_version {0} (expected {SIDECAR_SCHEMA_VERSION})")]
    UnsupportedVersion(u32),
    #[error("sidecar checksum mismatch: expected 0x{expected:08x}, computed 0x{computed:08x}")]
    ChecksumMismatch { expected: u32, computed: u32 },
    #[error("invalid sidecar data: {0}")]
    InvalidData(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SidecarPayload {
    pub profiles: Vec<ActorProfile>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_data: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub quests: BTreeMap<String, QuestRuntimeState>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub active_schedules: BTreeMap<u64, String>,
}

/// Versioned, checksummed UTF-8 JSON sidecar envelope isolated per native game save slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SidecarEnvelope {
    pub magic: String,
    pub schema_version: u32,
    pub save_slot_hash: u64,
    pub saved_at_sim_sec: f64,
    pub checksum: u32,
    pub payload: SidecarPayload,
}

fn fnv1a_update(mut h: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    h
}

/// Deterministic 32-bit FNV-1a checksum over canonical JSON payload bytes.
pub fn compute_payload_checksum(payload: &SidecarPayload) -> Result<u32, PersistenceError> {
    let bytes = serde_json::to_vec(payload)?;
    Ok(fnv1a_update(0x811c9dc5, &bytes))
}

/// Deterministic 32-bit FNV-1a checksum over envelope metadata and canonical JSON payload bytes.
pub fn compute_envelope_checksum(
    schema_version: u32,
    save_slot_hash: u64,
    saved_at_sim_sec: f64,
    payload: &SidecarPayload,
) -> Result<u32, PersistenceError> {
    let payload_bytes = serde_json::to_vec(payload)?;
    let mut h: u32 = 0x811c9dc5;
    h = fnv1a_update(h, &schema_version.to_le_bytes());
    h = fnv1a_update(h, &save_slot_hash.to_le_bytes());
    h = fnv1a_update(h, &saved_at_sim_sec.to_bits().to_le_bytes());
    h = fnv1a_update(h, &payload_bytes);
    Ok(h)
}

fn validate_profile(p: &ActorProfile) -> Result<(), PersistenceError> {
    if !p.personality.boldness.is_finite()
        || !p.personality.sociability.is_finite()
        || !p.personality.volatility.is_finite()
    {
        return Err(PersistenceError::InvalidData(format!(
            "non-finite personality traits on actor {}",
            p.actor_seed
        )));
    }
    if !p.stamina.is_finite()
        || !p.comfort.is_finite()
        || !p.stress.is_finite()
        || !p.engagement.is_finite()
    {
        return Err(PersistenceError::InvalidData(format!(
            "non-finite core meters on actor {}",
            p.actor_seed
        )));
    }
    for (name, m) in &p.custom_meters {
        if !m.value.is_finite()
            || !m.decay_per_sec.is_finite()
            || !m.min.is_finite()
            || !m.max.is_finite()
            || m.min > m.max
        {
            return Err(PersistenceError::InvalidData(format!(
                "invalid custom meter `{name}` on actor {}",
                p.actor_seed
            )));
        }
    }
    for (tag, exp) in &p.status_tags {
        if let Some(t) = exp {
            if !t.is_finite() {
                return Err(PersistenceError::InvalidData(format!(
                    "non-finite status tag expiry `{tag}` on actor {}",
                    p.actor_seed
                )));
            }
        }
    }
    for (&partner, rel) in &p.relationships {
        if !rel.familiarity.is_finite() || !rel.trust.is_finite() || !rel.grudge.is_finite() {
            return Err(PersistenceError::InvalidData(format!(
                "non-finite relationship with partner {partner} on actor {}",
                p.actor_seed
            )));
        }
    }
    for (tname, timer) in &p.game_timers {
        if !timer.expires_at_game_sec.is_finite()
            || timer
                .repeat_interval_sec
                .is_some_and(|r| !r.is_finite() || r <= 0.0)
        {
            return Err(PersistenceError::InvalidData(format!(
                "invalid game_timer `{tname}` on actor {}",
                p.actor_seed
            )));
        }
    }
    Ok(())
}

/// Atomically write the sidecar JSON file (`.tmp` -> `sync_all` -> atomic `.bak` rotation -> rename).
pub fn save_sidecar_atomic(
    path: &Path,
    save_slot_hash: u64,
    saved_at_sim_sec: f64,
    registry: &ProfileRegistry,
) -> Result<SidecarEnvelope, PersistenceError> {
    save_sidecar_atomic_with_plugin_data(
        path,
        save_slot_hash,
        saved_at_sim_sec,
        registry,
        &BTreeMap::new(),
    )
}

/// Atomically write the sidecar JSON file including namespaced per-plugin cosave data.
pub fn save_sidecar_atomic_with_plugin_data(
    path: &Path,
    save_slot_hash: u64,
    saved_at_sim_sec: f64,
    registry: &ProfileRegistry,
    plugin_data: &BTreeMap<String, BTreeMap<String, String>>,
) -> Result<SidecarEnvelope, PersistenceError> {
    save_sidecar_atomic_full(
        path,
        save_slot_hash,
        saved_at_sim_sec,
        registry,
        plugin_data,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
}

/// Atomically write the full `GTASIM1` sidecar JSON file including profiles, plugin cosave data,
/// persistent quest graph states, and active 24h NPC schedule windows.
pub fn save_sidecar_atomic_full(
    path: &Path,
    save_slot_hash: u64,
    saved_at_sim_sec: f64,
    registry: &ProfileRegistry,
    plugin_data: &BTreeMap<String, BTreeMap<String, String>>,
    quests: &BTreeMap<String, QuestRuntimeState>,
    active_schedules: &BTreeMap<u64, String>,
) -> Result<SidecarEnvelope, PersistenceError> {
    if !saved_at_sim_sec.is_finite() {
        return Err(PersistenceError::InvalidData(
            "saved_at_sim_sec must be finite".into(),
        ));
    }
    validate_plugin_data(plugin_data)?;
    validate_quests(quests)?;
    validate_active_schedules(active_schedules)?;

    let mut profiles: Vec<ActorProfile> = registry
        .values()
        .filter(|p| p.tier != crate::profile::ActorTier::Ephemeral)
        .cloned()
        .map(|mut p| {
            p.last_touched_tick = 0;
            p
        })
        .collect();
    profiles.sort_by_key(|p| p.actor_seed);

    for p in &profiles {
        validate_profile(p)?;
    }

    let payload = SidecarPayload {
        profiles,
        plugin_data: plugin_data.clone(),
        quests: quests.clone(),
        active_schedules: active_schedules.clone(),
    };
    let checksum = compute_envelope_checksum(
        SIDECAR_SCHEMA_VERSION,
        save_slot_hash,
        saved_at_sim_sec,
        &payload,
    )?;
    let envelope = SidecarEnvelope {
        magic: SIDECAR_MAGIC.to_string(),
        schema_version: SIDECAR_SCHEMA_VERSION,
        save_slot_hash,
        saved_at_sim_sec,
        checksum,
        payload,
    };

    let json = serde_json::to_vec_pretty(&envelope)?;
    write_file_atomic_with_rolling_backups(path, &json, DEFAULT_SIDECAR_BACKUP_GENERATIONS)?;
    Ok(envelope)
}

/// Load and verify a sidecar file's size, magic, schema version, profile bounds, and envelope checksum.
pub fn load_sidecar(path: &Path) -> Result<SidecarEnvelope, PersistenceError> {
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > MAX_SIDECAR_BYTES as u64 {
        return Err(PersistenceError::InvalidData(format!(
            "sidecar file size {} exceeds limit of {} bytes",
            meta.len(),
            MAX_SIDECAR_BYTES
        )));
    }
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(MAX_SIDECAR_BYTES));
    file.take(MAX_SIDECAR_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SIDECAR_BYTES {
        return Err(PersistenceError::InvalidData(format!(
            "sidecar file exceeds limit of {} bytes",
            MAX_SIDECAR_BYTES
        )));
    }

    let raw: serde_json::Value = serde_json::from_slice(&bytes)?;
    let magic = raw
        .get("magic")
        .and_then(|v| v.as_str())
        .ok_or_else(|| PersistenceError::InvalidMagic("<missing>".into()))?;
    if magic != SIDECAR_MAGIC {
        return Err(PersistenceError::InvalidMagic(magic.to_string()));
    }
    let version_u64 = raw
        .get("schema_version")
        .and_then(|v| v.as_u64())
        .ok_or(PersistenceError::UnsupportedVersion(0))?;
    let version = u32::try_from(version_u64).unwrap_or(u32::MAX);
    if version != SIDECAR_SCHEMA_VERSION {
        return Err(PersistenceError::UnsupportedVersion(version));
    }
    if let Some(count) = raw
        .get("payload")
        .and_then(|p| p.get("profiles"))
        .and_then(|v| v.as_array())
        .map(Vec::len)
    {
        if count > MAX_SIDECAR_PROFILES {
            return Err(PersistenceError::InvalidData(format!(
                "sidecar profile count {count} exceeds limit of {MAX_SIDECAR_PROFILES}"
            )));
        }
    }

    let env: SidecarEnvelope = serde_json::from_value(raw)?;
    if env.payload.profiles.len() > MAX_SIDECAR_PROFILES {
        return Err(PersistenceError::InvalidData(format!(
            "sidecar profile count {} exceeds limit of {MAX_SIDECAR_PROFILES}",
            env.payload.profiles.len()
        )));
    }
    if !env.saved_at_sim_sec.is_finite() {
        return Err(PersistenceError::InvalidData(
            "saved_at_sim_sec must be finite".into(),
        ));
    }

    let computed = compute_envelope_checksum(
        env.schema_version,
        env.save_slot_hash,
        env.saved_at_sim_sec,
        &env.payload,
    )?;
    if computed != env.checksum {
        return Err(PersistenceError::ChecksumMismatch {
            expected: env.checksum,
            computed,
        });
    }
    for p in &env.payload.profiles {
        validate_profile(p)?;
    }
    validate_plugin_data(&env.payload.plugin_data)?;
    validate_quests(&env.payload.quests)?;
    validate_active_schedules(&env.payload.active_schedules)?;
    Ok(env)
}

fn validate_quests(
    quests: &BTreeMap<String, QuestRuntimeState>,
) -> Result<(), PersistenceError> {
    if quests.len() > MAX_SIDECAR_QUESTS {
        return Err(PersistenceError::InvalidData(format!(
            "quest count {} exceeds limit of {MAX_SIDECAR_QUESTS}",
            quests.len()
        )));
    }
    for (id, st) in quests {
        if id.is_empty() || id.len() > 128 || !st.stage_entered_game_sec.is_finite() {
            return Err(PersistenceError::InvalidData(format!(
                "invalid quest state entry `{id}`"
            )));
        }
    }
    Ok(())
}

fn validate_active_schedules(schedules: &BTreeMap<u64, String>) -> Result<(), PersistenceError> {
    if schedules.len() > MAX_SIDECAR_SCHEDULES {
        return Err(PersistenceError::InvalidData(format!(
            "active schedule count {} exceeds limit of {MAX_SIDECAR_SCHEDULES}",
            schedules.len()
        )));
    }
    for (&seed, win_id) in schedules {
        if win_id.is_empty() || win_id.len() > 128 {
            return Err(PersistenceError::InvalidData(format!(
                "invalid schedule window id for actor {seed}"
            )));
        }
    }
    Ok(())
}

fn validate_plugin_data(
    plugin_data: &BTreeMap<String, BTreeMap<String, String>>,
) -> Result<(), PersistenceError> {
    if plugin_data.len() > MAX_PLUGIN_COSAVE_PLUGINS {
        return Err(PersistenceError::InvalidData(format!(
            "plugin_data plugin count {} exceeds limit of {MAX_PLUGIN_COSAVE_PLUGINS}",
            plugin_data.len()
        )));
    }
    for (plugin_id, kv) in plugin_data {
        if plugin_id.is_empty() || plugin_id.len() > 128 {
            return Err(PersistenceError::InvalidData(
                "plugin_data plugin_id must be 1..=128 bytes".into(),
            ));
        }
        if kv.len() > MAX_PLUGIN_COSAVE_KEYS {
            return Err(PersistenceError::InvalidData(format!(
                "plugin_data key count {} for `{plugin_id}` exceeds limit of {MAX_PLUGIN_COSAVE_KEYS}",
                kv.len()
            )));
        }
        for (k, v) in kv {
            if k.is_empty() || k.len() > 256 {
                return Err(PersistenceError::InvalidData(format!(
                    "plugin_data key for `{plugin_id}` must be 1..=256 bytes"
                )));
            }
            if v.len() > MAX_PLUGIN_COSAVE_VAL_BYTES {
                return Err(PersistenceError::InvalidData(format!(
                    "plugin_data value for `{plugin_id}:{k}` exceeds limit of {MAX_PLUGIN_COSAVE_VAL_BYTES} bytes"
                )));
            }
        }
    }
    Ok(())
}

/// Load a sidecar from `path`, falling back through up to `DEFAULT_SIDECAR_BACKUP_GENERATIONS`
/// rolling `.bak*` files on failure. Returns `(envelope, used_backup)`.
pub fn load_sidecar_with_backup(path: &Path) -> Result<(SidecarEnvelope, bool), PersistenceError> {
    match load_sidecar(path) {
        Ok(env) => Ok((env, false)),
        Err(primary_err) => {
            for gen in 1..=DEFAULT_SIDECAR_BACKUP_GENERATIONS {
                let bak_path = backup_generation_path_for(path, gen);
                if bak_path.exists() {
                    if let Ok(env) = load_sidecar(&bak_path) {
                        return Ok((env, true));
                    }
                }
            }
            Err(primary_err)
        }
    }
}
