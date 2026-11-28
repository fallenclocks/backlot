use std::{
    fs::File,
    io::Read,
    path::Path,
};

use backlot_bridge::{backup_path_for, write_file_atomic_with_backup};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::profile::{ActorProfile, ProfileRegistry};

pub const SIDECAR_MAGIC: &str = "GTASIM1";
pub const SIDECAR_SCHEMA_VERSION: u32 = 1;
pub const MAX_SIDECAR_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_SIDECAR_PROFILES: usize = 16_384;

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
    Ok(())
}

/// Atomically write the sidecar JSON file (`.tmp` -> `sync_all` -> atomic `.bak` rotation -> rename).
pub fn save_sidecar_atomic(
    path: &Path,
    save_slot_hash: u64,
    saved_at_sim_sec: f64,
    registry: &ProfileRegistry,
) -> Result<SidecarEnvelope, PersistenceError> {
    if !saved_at_sim_sec.is_finite() {
        return Err(PersistenceError::InvalidData(
            "saved_at_sim_sec must be finite".into(),
        ));
    }

    let mut profiles: Vec<ActorProfile> = registry
        .values()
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

    let payload = SidecarPayload { profiles };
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
    write_file_atomic_with_backup(path, &json)?;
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
    Ok(env)
}

/// Load a sidecar from `path`, falling back to `<file_name>.bak` on failure.
/// Returns `(envelope, used_backup)`.
pub fn load_sidecar_with_backup(path: &Path) -> Result<(SidecarEnvelope, bool), PersistenceError> {
    match load_sidecar(path) {
        Ok(env) => Ok((env, false)),
        Err(primary_err) => {
            let bak_path = backup_path_for(path);
            if bak_path.exists() {
                match load_sidecar(&bak_path) {
                    Ok(env) => Ok((env, true)),
                    Err(_) => Err(primary_err),
                }
            } else {
                Err(primary_err)
            }
        }
    }
}
