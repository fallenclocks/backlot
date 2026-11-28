use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
};

use backlot_bridge::write_file_atomic;
use serde::{Deserialize, Serialize};

/// Maximum permitted byte size of a persisted alignment nudge store file (4 MiB).
pub const MAX_NUDGE_BYTES: u64 = 4 * 1024 * 1024;

/// Canonical key for persisting per-pair alignment nudges across sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NudgeKey {
    pub scene_hash: u64,
    pub skel_a: u64,
    pub skel_b: u64,
}

/// Live user/modder offset tweak applied on top of automatic Two-Bone IK retargeting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct AlignmentNudge {
    pub dx_m: f32,
    pub dy_m: f32,
    pub dz_m: f32,
    pub yaw_rad: f32,
}

fn clamp_finite(val: f32, min: f32, max: f32) -> f32 {
    if val.is_finite() {
        val.clamp(min, max)
    } else {
        0.0
    }
}

impl AlignmentNudge {
    pub fn clamped(self) -> Self {
        Self {
            dx_m: clamp_finite(self.dx_m, -0.35, 0.35),
            dy_m: clamp_finite(self.dy_m, -0.35, 0.35),
            dz_m: clamp_finite(self.dz_m, -0.35, 0.35),
            yaw_rad: clamp_finite(self.yaw_rad, -std::f32::consts::PI, std::f32::consts::PI),
        }
    }

    pub fn is_zero(self) -> bool {
        self.dx_m.abs() < 1e-4
            && self.dy_m.abs() < 1e-4
            && self.dz_m.abs() < 1e-4
            && self.yaw_rad.abs() < 1e-4
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct NudgeEnvelope {
    version: u32,
    entries: Vec<(NudgeKey, AlignmentNudge)>,
}

/// Persistent per-pair alignment nudge store ("fix once, stays fixed" cache).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct AlignmentNudgeStore {
    entries: BTreeMap<NudgeKey, AlignmentNudge>,
}

impl AlignmentNudgeStore {
    pub fn get(&self, key: NudgeKey) -> AlignmentNudge {
        self.entries.get(&key).copied().unwrap_or_default()
    }

    pub fn set(&mut self, key: NudgeKey, nudge: AlignmentNudge) {
        let clamped = nudge.clamped();
        if clamped.is_zero() {
            self.entries.remove(&key);
        } else {
            self.entries.insert(key, clamped);
        }
    }

    pub fn remove(&mut self, key: NudgeKey) -> Option<AlignmentNudge> {
        self.entries.remove(&key)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn save_atomic(&self, path: &Path) -> io::Result<()> {
        let env = NudgeEnvelope {
            version: 1,
            entries: self.entries.iter().map(|(&k, &v)| (k, v)).collect(),
        };
        let bytes = serde_json::to_vec_pretty(&env)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        write_file_atomic(path, &bytes)
    }

    pub fn load_or_default(path: &Path) -> io::Result<Self> {
        let file = match fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let meta = file.metadata()?;
        if meta.len() > MAX_NUDGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("nudge store exceeds maximum size of {MAX_NUDGE_BYTES} bytes"),
            ));
        }
        let mut bytes = Vec::new();
        file.take(MAX_NUDGE_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if (bytes.len() as u64) > MAX_NUDGE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("nudge store exceeds maximum size of {MAX_NUDGE_BYTES} bytes"),
            ));
        }
        let env: NudgeEnvelope = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if env.version != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported nudge store version {}", env.version),
            ));
        }
        let mut store = Self::default();
        for (k, v) in env.entries {
            store.set(k, v);
        }
        Ok(store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nudge_store_clamps_prunes_zero_and_roundtrips_atomically() {
        let mut store = AlignmentNudgeStore::default();
        let key = NudgeKey {
            scene_hash: 0x1234,
            skel_a: 0xAAAA,
            skel_b: 0xBBBB,
        };
        store.set(
            key,
            AlignmentNudge {
                dx_m: 1.5,
                dy_m: -0.04,
                dz_m: 0.02,
                yaw_rad: 0.1,
            },
        );
        let got = store.get(key);
        assert!((got.dx_m - 0.35).abs() < 1e-5);
        assert!((got.dy_m + 0.04).abs() < 1e-5);

        let path = std::env::temp_dir().join("backlot_nudge_test.json");
        store.save_atomic(&path).unwrap();
        let loaded = AlignmentNudgeStore::load_or_default(&path).unwrap();
        assert_eq!(loaded, store);
        let _ = fs::remove_file(&path);

        store.set(key, AlignmentNudge::default());
        assert!(store.is_empty());
    }
}
