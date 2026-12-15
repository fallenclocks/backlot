use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{bridge::AnimDictStatus, types::TickId};

/// Status alias shared across all refcounted streamable RAGE asset kinds.
pub type StreamResourceStatus = AnimDictStatus;

/// RAGE asset class managed by [`ResourceStreamLedger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamResourceKind {
    Model,
    AnimDict,
    PtfxAsset,
}

/// Unique `(kind, hash)` key for refcounted streaming entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StreamResourceKey {
    pub kind: StreamResourceKind,
    pub hash: u64,
}

/// Refcount and streaming readiness state for a single requested resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamResourceEntry {
    pub refs: u32,
    pub status: StreamResourceStatus,
    pub last_requested_tick: TickId,
}

/// Shared refcounting ledger preventing premature asset unloads across concurrent
/// scenes, direct clips, props, and vehicle spawns.
#[derive(Debug, Default, Clone)]
pub struct ResourceStreamLedger {
    entries: BTreeMap<StreamResourceKey, StreamResourceEntry>,
    names: BTreeMap<StreamResourceKey, String>,
    unmatched_releases: u64,
}

impl ResourceStreamLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Associate a canonical asset name with `(kind, hash)` without incrementing refs.
    pub fn register_name(&mut self, kind: StreamResourceKind, hash: u64, name: impl Into<String>) {
        self.names
            .insert(StreamResourceKey { kind, hash }, name.into());
    }

    /// Increment refcount for `(kind, hash)`.
    /// Returns `true` when transitioning `0 -> 1` (caller should enqueue engine stream request).
    pub fn request(
        &mut self,
        kind: StreamResourceKind,
        hash: u64,
        name: Option<&str>,
        tick: TickId,
    ) -> bool {
        let key = StreamResourceKey { kind, hash };
        if let Some(n) = name {
            if !n.is_empty() {
                self.names.insert(key, n.to_string());
            }
        }
        let mut newly_requested = false;
        self.entries
            .entry(key)
            .and_modify(|e| {
                if e.refs == 0 {
                    newly_requested = true;
                }
                e.refs = e.refs.saturating_add(1);
                e.last_requested_tick = tick;
            })
            .or_insert_with(|| {
                newly_requested = true;
                StreamResourceEntry {
                    refs: 1,
                    status: StreamResourceStatus::Loading,
                    last_requested_tick: tick,
                }
            });
        newly_requested
    }

    /// Decrement refcount for `(kind, hash)`.
    /// Returns `Some(known_name)` when refcount drops `1 -> 0` (caller may safely unload),
    /// or `None` when still referenced elsewhere or not tracked.
    pub fn release_taking_name(
        &mut self,
        kind: StreamResourceKind,
        hash: u64,
    ) -> Option<Option<String>> {
        self.release(kind, hash)
            .then(|| self.names.get(&StreamResourceKey { kind, hash }).cloned())
    }

    /// Decrement refcount for `(kind, hash)`. Returns `true` iff refcount dropped `1 -> 0`.
    pub fn release(&mut self, kind: StreamResourceKind, hash: u64) -> bool {
        let key = StreamResourceKey { kind, hash };
        let Some(entry) = self.entries.get_mut(&key).filter(|entry| entry.refs > 0) else {
            // Status observations can exist without any request.
            self.unmatched_releases = self.unmatched_releases.saturating_add(1);
            return false;
        };
        entry.refs -= 1;
        if entry.refs != 0 {
            return false;
        }
        self.entries.remove(&key);
        true
    }

    /// Cumulative releases without an owner, retained across clears.
    pub fn unmatched_releases(&self) -> u64 {
        self.unmatched_releases
    }

    /// Update the backend-observed readiness status for an active entry.
    pub fn set_status(
        &mut self,
        kind: StreamResourceKind,
        hash: u64,
        status: StreamResourceStatus,
    ) {
        let key = StreamResourceKey { kind, hash };
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.status = status;
        } else if status != StreamResourceStatus::Unloaded {
            self.entries.insert(
                key,
                StreamResourceEntry {
                    refs: 0,
                    status,
                    last_requested_tick: 0,
                },
            );
        }
    }

    pub fn status(&self, kind: StreamResourceKind, hash: u64) -> StreamResourceStatus {
        self.entries
            .get(&StreamResourceKey { kind, hash })
            .map(|e| e.status)
            .unwrap_or(StreamResourceStatus::Unloaded)
    }

    pub fn refs(&self, kind: StreamResourceKind, hash: u64) -> u32 {
        self.entries
            .get(&StreamResourceKey { kind, hash })
            .map(|e| e.refs)
            .unwrap_or(0)
    }

    pub fn name(&self, kind: StreamResourceKind, hash: u64) -> Option<&str> {
        self.names
            .get(&StreamResourceKey { kind, hash })
            .map(String::as_str)
    }

    pub fn loaded_of_kind(&self, kind: StreamResourceKind) -> Vec<u64> {
        self.iter_loaded_of_kind(kind).collect()
    }

    pub fn iter_loaded_of_kind(&self, kind: StreamResourceKind) -> impl Iterator<Item = u64> + '_ {
        self.entries
            .iter()
            .filter_map(move |(k, e)| {
                (k.kind == kind && e.status == StreamResourceStatus::Loaded).then_some(k.hash)
            })
    }

    pub fn keys_of_kind(&self, kind: StreamResourceKind) -> Vec<u64> {
        self.entries
            .keys()
            .filter_map(|k| (k.kind == kind).then_some(k.hash))
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_release_ignores_unowned_status_and_cleared_requests() {
        let mut ledger = ResourceStreamLedger::new();
        for kind in [
            StreamResourceKind::AnimDict,
            StreamResourceKind::Model,
            StreamResourceKind::PtfxAsset,
        ] {
            ledger.set_status(kind, 1, StreamResourceStatus::Loaded);
            assert_eq!(ledger.release_taking_name(kind, 1), None);
            assert_eq!(ledger.status(kind, 1), StreamResourceStatus::Loaded);
            assert!(ledger.request(kind, 1, None, 0));
            ledger.clear();
            assert!(!ledger.release(kind, 1));
            assert!(ledger.is_empty());
        }
        assert_eq!(ledger.unmatched_releases(), 6);
    }

    #[test]
    fn refcounting_unloads_only_when_last_holder_releases() {
        let mut ledger = ResourceStreamLedger::new();
        assert!(ledger.request(
            StreamResourceKind::AnimDict,
            0x1111,
            Some("amb@idle"),
            10
        ));
        assert!(!ledger.request(
            StreamResourceKind::AnimDict,
            0x1111,
            None,
            11
        ));
        assert_eq!(ledger.refs(StreamResourceKind::AnimDict, 0x1111), 2);
        assert_eq!(
            ledger.name(StreamResourceKind::AnimDict, 0x1111),
            Some("amb@idle")
        );

        ledger.set_status(StreamResourceKind::AnimDict, 0x1111, StreamResourceStatus::Loaded);
        assert_eq!(
            ledger.loaded_of_kind(StreamResourceKind::AnimDict),
            vec![0x1111]
        );

        assert!(!ledger.release(StreamResourceKind::AnimDict, 0x1111));
        assert_eq!(ledger.refs(StreamResourceKind::AnimDict, 0x1111), 1);

        let unloaded_name = ledger.release_taking_name(StreamResourceKind::AnimDict, 0x1111);
        assert_eq!(unloaded_name, Some(Some("amb@idle".to_string())));
        assert_eq!(
            ledger.status(StreamResourceKind::AnimDict, 0x1111),
            StreamResourceStatus::Unloaded
        );
    }
}
