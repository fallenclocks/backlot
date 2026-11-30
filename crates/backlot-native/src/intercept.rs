use std::collections::{BTreeMap, VecDeque};

use backlot_bridge::{AnimClipHash, AnimDictHash, TickId};
pub use backlot_bridge::{
    EventInterceptionDecision, EventInterceptionPipeline, EventInterceptionRule,
    EventInterceptionStats, EventSource, InterceptedGameEvent,
};
use serde::{Deserialize, Serialize};

/// Sniffed live `DATABINDING` tree operation captured while Pause Menu / Settings UI runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SniffedDatabindingEntry {
    pub op: String,
    pub path: String,
    pub alias: String,
    pub value_preview: String,
    pub tick: TickId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SniffedUiAppTransition {
    pub app_hash: u32,
    pub entry_hash: u32,
    pub tick: TickId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SniffedEventEntry {
    pub event: InterceptedGameEvent,
    pub outcome: String,
}

pub const DEFAULT_SNIFFER_RING_CAP: usize = 512;

/// Bounded runtime sniffer ring buffer serializable to JSON for `DumpKind::{Databinding, Events}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuntimeSnifferLog {
    pub max_entries: usize,
    pub databinding_entries: VecDeque<SniffedDatabindingEntry>,
    pub uiapp_transitions: VecDeque<SniffedUiAppTransition>,
    pub event_entries: VecDeque<SniffedEventEntry>,
}

impl Default for RuntimeSnifferLog {
    fn default() -> Self {
        Self::new(DEFAULT_SNIFFER_RING_CAP)
    }
}

impl RuntimeSnifferLog {
    pub fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(16);
        Self {
            max_entries: cap,
            databinding_entries: VecDeque::with_capacity(cap.min(64)),
            uiapp_transitions: VecDeque::with_capacity(cap.min(64)),
            event_entries: VecDeque::with_capacity(cap.min(64)),
        }
    }

    pub fn push_databinding(&mut self, entry: SniffedDatabindingEntry) {
        if self.databinding_entries.len() >= self.max_entries {
            self.databinding_entries.pop_front();
        }
        self.databinding_entries.push_back(entry);
    }

    pub fn push_uiapp_transition(&mut self, entry: SniffedUiAppTransition) {
        if self.uiapp_transitions.len() >= self.max_entries {
            self.uiapp_transitions.pop_front();
        }
        self.uiapp_transitions.push_back(entry);
    }

    pub fn push_event(&mut self, event: InterceptedGameEvent, outcome: impl Into<String>) {
        if self.event_entries.len() >= self.max_entries {
            self.event_entries.pop_front();
        }
        self.event_entries.push_back(SniffedEventEntry {
            event,
            outcome: outcome.into(),
        });
    }
}

/// Host-side reverse string table for native `.ycd` streaming and `TASK_PLAY_ANIM` / `STOP_ANIM_TASK`.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AnimStringRegistry {
    dicts: BTreeMap<AnimDictHash, String>,
    clips: BTreeMap<AnimClipHash, String>,
}

impl AnimStringRegistry {
    pub fn register_dict(&mut self, dict_name: &str) -> AnimDictHash {
        let hash = backlot_bridge::hash_canonical_str(dict_name);
        self.dicts.insert(hash, dict_name.to_string());
        hash
    }

    pub fn register_clip(&mut self, clip_name: &str) -> AnimClipHash {
        let hash = backlot_bridge::hash_canonical_str(clip_name);
        self.clips.insert(hash, clip_name.to_string());
        hash
    }

    pub fn register_dict_with_hash(&mut self, hash: AnimDictHash, dict_name: String) {
        self.dicts.insert(hash, dict_name);
    }

    pub fn register_clip_with_hash(&mut self, hash: AnimClipHash, clip_name: String) {
        self.clips.insert(hash, clip_name);
    }

    pub fn dict_name(&self, hash: AnimDictHash) -> Option<&str> {
        self.dicts.get(&hash).map(String::as_str)
    }

    pub fn clip_name(&self, hash: AnimClipHash) -> Option<&str> {
        self.clips.get(&hash).map(String::as_str)
    }

    pub fn dict_count(&self) -> usize {
        self.dicts.len()
    }

    pub fn clip_count(&self) -> usize {
        self.clips.len()
    }
}
