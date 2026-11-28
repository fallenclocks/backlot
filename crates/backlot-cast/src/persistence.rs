use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::profile::{ActorProfile, ProfileRegistry};

pub const SIDECAR_MAGIC: &str = "GTASIM1";
pub const SIDECAR_SCHEMA_VERSION: u32 = 1;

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

/// Deterministic 32-bit FNV-1a checksum over canonical JSON payload bytes.
pub fn compute_payload_checksum(payload: &SidecarPayload) -> Result<u32, PersistenceError> {
    let bytes = serde_json::to_vec(payload)?;
    let mut h: u32 = 0x811c9dc5;
    for b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(0x01000193);
    }
    Ok(h)
}

/// Atomically write the sidecar JSON file (`.tmp` -> `sync_all` -> rotate `.bak` -> rename).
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
        for (name, m) in &p.custom_meters {
            if !m.value.is_finite() || !m.min.is_finite() || !m.max.is_finite() || m.min > m.max {
                return Err(PersistenceError::InvalidData(format!(
                    "invalid custom meter `{name}` on actor {}",
                    p.actor_seed
                )));
            }
        }
    }

    let payload = SidecarPayload { profiles };
    let checksum = compute_payload_checksum(&payload)?;
    let envelope = SidecarEnvelope {
        magic: SIDECAR_MAGIC.to_string(),
        schema_version: SIDECAR_SCHEMA_VERSION,
        save_slot_hash,
        saved_at_sim_sec,
        checksum,
        payload,
    };

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("sidecar.simstate");
    let tmp_path = path.with_file_name(format!("{file_name}.{}.tmp", std::process::id()));
    let bak_path = path.with_file_name(format!("{file_name}.bak"));
    let json = serde_json::to_vec_pretty(&envelope)?;

    let write_res = (|| -> Result<(), PersistenceError> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(&json)?;
        f.sync_all()?;
        if path.exists() {
            if let Ok(existing) = fs::read(path) {
                let mut bak = File::create(&bak_path)?;
                bak.write_all(&existing)?;
                bak.sync_all()?;
            }
        }
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res?;
    Ok(envelope)
}

/// Load and verify a sidecar file's magic, schema version, and payload checksum.
pub fn load_sidecar(path: &Path) -> Result<SidecarEnvelope, PersistenceError> {
    let bytes = fs::read(path)?;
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

    let env: SidecarEnvelope = serde_json::from_value(raw)?;
    let computed = compute_payload_checksum(&env.payload)?;
    if computed != env.checksum {
        return Err(PersistenceError::ChecksumMismatch {
            expected: env.checksum,
            computed,
        });
    }
    for p in &env.payload.profiles {
        for (name, m) in &p.custom_meters {
            if !m.value.is_finite() || !m.min.is_finite() || !m.max.is_finite() || m.min > m.max {
                return Err(PersistenceError::InvalidData(format!(
                    "corrupt meter bounds for `{name}` on actor {}",
                    p.actor_seed
                )));
            }
        }
    }
    Ok(env)
}
