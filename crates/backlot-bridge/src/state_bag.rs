//! Unified `StateBag` registry (FiveM/RedM pattern) unifying plugin cosave, actor-bound cosave,
//! cross-mod entity KV, scene-instance context, and keyed OR-flags behind one orthogonal API
//! with TTL reaping, prefix-filtered change notifications, and `GTASIM1` persistence support.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Maximum UTF-8 byte length for a state bag key.
pub const MAX_STATE_KEY_BYTES: usize = 128;

/// Maximum UTF-8 byte length for a string state bag value.
pub const MAX_STATE_STRING_BYTES: usize = 4096;

/// Target scope of a state bag entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum StateTarget {
    World,
    Plugin(u64),
    Actor(u64),
    Vehicle(u64),
    Scene(u64),
}

impl StateTarget {
    pub const fn target_kind_u8(self) -> u8 {
        match self {
            Self::World => 0,
            Self::Plugin(_) => 1,
            Self::Actor(_) => 2,
            Self::Vehicle(_) => 3,
            Self::Scene(_) => 4,
        }
    }

    pub const fn target_id(self) -> u64 {
        match self {
            Self::World => 0,
            Self::Plugin(id) | Self::Actor(id) | Self::Vehicle(id) | Self::Scene(id) => id,
        }
    }

    pub fn from_kind_and_id(kind: u8, id: u64) -> Option<Self> {
        match kind {
            0 => Some(Self::World),
            1 => Some(Self::Plugin(id)),
            2 => Some(Self::Actor(id)),
            3 => Some(Self::Vehicle(id)),
            4 => Some(Self::Scene(id)),
            _ => None,
        }
    }
}

/// Typed value stored inside a [`StateBagRegistry`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum StateValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
}

impl StateValue {
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Float(v) => v.is_finite(),
            Self::String(s) => s.len() <= MAX_STATE_STRING_BYTES,
            _ => true,
        }
    }
}

/// Options controlling visibility, persistence, and lifetime of a state bag write.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StateSetOptions {
    /// Persist across save/load in `GTASIM1` sidecars.
    #[serde(default)]
    pub persist: bool,
    /// Readable by other plugins (if `false`, private to `owner_id`).
    #[serde(default = "default_true")]
    pub shared: bool,
    /// Optional lifetime in simulation seconds.
    #[serde(default)]
    pub ttl_sec: Option<f64>,
}

fn default_true() -> bool {
    true
}

impl Default for StateSetOptions {
    fn default() -> Self {
        Self {
            persist: false,
            shared: true,
            ttl_sec: None,
        }
    }
}

/// Stored state bag entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateEntry {
    pub value: StateValue,
    pub owner_id: u64,
    #[serde(default)]
    pub persist: bool,
    #[serde(default = "default_true")]
    pub shared: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_sec: Option<f64>,
}

/// Change notification emitted whenever a state bag key is inserted, updated, removed, or expired.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateChangeEvent {
    pub target: StateTarget,
    pub key: String,
    pub owner_id: u64,
    pub old_value: Option<StateValue>,
    pub new_value: Option<StateValue>,
}

/// Persistent serializable snapshot of `persist == true` state bag entries.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PersistedStateBag {
    #[serde(default)]
    pub entries: Vec<(StateTarget, String, StateEntry)>,
}

/// Centralized key-value state bag store across `World`, `Plugin`, `Actor`, `Vehicle`, and `Scene`.
#[derive(Debug, Clone, Default)]
pub struct StateBagRegistry {
    entries: BTreeMap<(StateTarget, String), StateEntry>,
    pending_changes: Vec<StateChangeEvent>,
}

impl StateBagRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn validate_key(key: &str) -> bool {
        !key.is_empty() && key.len() <= MAX_STATE_KEY_BYTES
    }

    /// Set (or remove if `StateValue::Null`) a key on `target`.
    /// Returns `true` if the operation was valid and applied.
    pub fn set(
        &mut self,
        target: StateTarget,
        key: impl Into<String>,
        value: StateValue,
        owner_id: u64,
        opts: StateSetOptions,
        now_sec: f64,
    ) -> bool {
        let key = key.into();
        if !Self::validate_key(&key) || !value.is_valid() {
            return false;
        }
        if let Some(ttl) = opts.ttl_sec {
            if !ttl.is_finite() || ttl <= 0.0 {
                return false;
            }
        }

        let map_key = (target, key.clone());

        // Enforce ownership for private (`shared == false`) keys.
        if let Some(existing) = self.entries.get(&map_key) {
            if !existing.shared && existing.owner_id != owner_id {
                return false;
            }
        }

        if matches!(value, StateValue::Null) {
            if let Some(prev) = self.entries.remove(&map_key) {
                self.pending_changes.push(StateChangeEvent {
                    target,
                    key,
                    owner_id,
                    old_value: Some(prev.value),
                    new_value: None,
                });
            }
            return true;
        }

        let expires_at_sec = opts.ttl_sec.map(|ttl| now_sec + ttl);
        let entry = StateEntry {
            value: value.clone(),
            owner_id,
            persist: opts.persist,
            shared: opts.shared,
            expires_at_sec,
        };

        let old_value = self.entries.insert(map_key, entry).map(|e| e.value);
        if old_value.as_ref() != Some(&value) {
            self.pending_changes.push(StateChangeEvent {
                target,
                key,
                owner_id,
                old_value,
                new_value: Some(value),
            });
        }
        true
    }

    /// Read a key visible to `requester_owner_id` (shared keys are visible to everyone;
    /// private keys only to their owner; `requester_owner_id == 0` acts as host/admin read).
    pub fn get(
        &self,
        target: StateTarget,
        key: &str,
        requester_owner_id: u64,
    ) -> Option<&StateValue> {
        let entry = self.entries.get(&(target, key.to_string()))?;
        if entry.shared || requester_owner_id == 0 || entry.owner_id == requester_owner_id {
            Some(&entry.value)
        } else {
            None
        }
    }

    /// List all keys on `target` matching an optional prefix and visible to `requester_owner_id`.
    pub fn list_prefix(
        &self,
        target: StateTarget,
        prefix: &str,
        requester_owner_id: u64,
    ) -> Vec<(&str, &StateValue)> {
        self.entries
            .iter()
            .filter_map(|((t, k), e)| {
                if *t == target
                    && k.starts_with(prefix)
                    && (e.shared || requester_owner_id == 0 || e.owner_id == requester_owner_id)
                {
                    Some((k.as_str(), &e.value))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Remove all entries belonging to a destroyed target (e.g., despawned actor or ended scene).
    pub fn clear_target(&mut self, target: StateTarget) -> usize {
        let mut removed = Vec::new();
        self.entries.retain(|(t, k), e| {
            if *t == target {
                removed.push((k.clone(), e.owner_id, e.value.clone()));
                false
            } else {
                true
            }
        });
        let count = removed.len();
        for (key, owner_id, old_val) in removed {
            self.pending_changes.push(StateChangeEvent {
                target,
                key,
                owner_id,
                old_value: Some(old_val),
                new_value: None,
            });
        }
        count
    }

    /// Remove all transient (`persist == false`) entries owned by an unloaded plugin.
    pub fn release_owner_transient(&mut self, owner_id: u64) -> usize {
        let mut removed = Vec::new();
        self.entries.retain(|(t, k), e| {
            if e.owner_id == owner_id && !e.persist {
                removed.push((*t, k.clone(), e.value.clone()));
                false
            } else {
                true
            }
        });
        let count = removed.len();
        for (target, key, old_val) in removed {
            self.pending_changes.push(StateChangeEvent {
                target,
                key,
                owner_id,
                old_value: Some(old_val),
                new_value: None,
            });
        }
        count
    }

    /// Reap all TTL-expired entries at `now_sec` and queue removal notifications.
    pub fn reap_expired(&mut self, now_sec: f64) -> usize {
        let mut expired = Vec::new();
        self.entries.retain(|(t, k), e| match e.expires_at_sec {
            Some(exp) if exp <= now_sec => {
                expired.push((*t, k.clone(), e.owner_id, e.value.clone()));
                false
            }
            _ => true,
        });
        let count = expired.len();
        for (target, key, owner_id, old_val) in expired {
            self.pending_changes.push(StateChangeEvent {
                target,
                key,
                owner_id,
                old_value: Some(old_val),
                new_value: None,
            });
        }
        count
    }

    /// Drain queued state-change notifications for hook dispatch.
    pub fn drain_changes(&mut self) -> Vec<StateChangeEvent> {
        std::mem::take(&mut self.pending_changes)
    }

    /// Export all `persist == true` entries for sidecar serialization.
    pub fn export_persisted(&self) -> PersistedStateBag {
        let entries = self
            .entries
            .iter()
            .filter(|(_, e)| e.persist)
            .map(|((t, k), e)| (*t, k.clone(), e.clone()))
            .collect();
        PersistedStateBag { entries }
    }

    /// Rehydrate persisted entries from a loaded sidecar (clearing previous state).
    pub fn import_persisted(&mut self, bag: &PersistedStateBag) {
        self.entries.clear();
        self.pending_changes.clear();
        for (target, key, entry) in &bag.entries {
            if Self::validate_key(key) && entry.value.is_valid() {
                let mut e = entry.clone();
                e.persist = true;
                self.entries.insert((*target, key.clone()), e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_bag_enforces_visibility_ttl_changes_and_persistence() {
        let mut bag = StateBagRegistry::new();
        let actor = StateTarget::Actor(42);

        // Shared persistent entry written by plugin 1.
        assert!(bag.set(
            actor,
            "medical:bleeding",
            StateValue::Float(0.75),
            1,
            StateSetOptions {
                persist: true,
                shared: true,
                ttl_sec: None,
            },
            10.0,
        ));
        // Private transient entry with TTL written by plugin 1.
        assert!(bag.set(
            actor,
            "secret:note",
            StateValue::String("classified".into()),
            1,
            StateSetOptions {
                persist: false,
                shared: false,
                ttl_sec: Some(5.0),
            },
            10.0,
        ));

        // Plugin 2 can read shared key, cannot read or overwrite private key.
        assert_eq!(bag.get(actor, "medical:bleeding", 2), Some(&StateValue::Float(0.75)));
        assert_eq!(bag.get(actor, "secret:note", 2), None);
        assert!(!bag.set(
            actor,
            "secret:note",
            StateValue::String("tamper".into()),
            2,
            StateSetOptions::default(),
            11.0,
        ));
        assert_eq!(
            bag.get(actor, "secret:note", 1),
            Some(&StateValue::String("classified".into()))
        );

        let changes = bag.drain_changes();
        assert_eq!(changes.len(), 2);

        // TTL expiry reaps private entry at t=16.0.
        assert_eq!(bag.reap_expired(16.0), 1);
        assert_eq!(bag.get(actor, "secret:note", 1), None);
        assert_eq!(bag.drain_changes().len(), 1);

        // Persistence roundtrip preserves only persist == true entries.
        assert!(bag.set(
            StateTarget::Scene(7),
            "context:stealth",
            StateValue::Bool(true),
            1,
            StateSetOptions {
                persist: false,
                shared: true,
                ttl_sec: None,
            },
            16.0,
        ));
        let persisted = bag.export_persisted();
        assert_eq!(persisted.entries.len(), 1);
        let mut restored = StateBagRegistry::new();
        restored.import_persisted(&persisted);
        assert_eq!(
            restored.get(actor, "medical:bleeding", 2),
            Some(&StateValue::Float(0.75))
        );
        assert_eq!(restored.get(StateTarget::Scene(7), "context:stealth", 1), None);
    }
}
