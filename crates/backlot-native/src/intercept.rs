use std::collections::{BTreeMap, VecDeque};

use backlot_bridge::{AnimClipHash, AnimDictHash, EntityHandle, TickId};
use serde::{Deserialize, Serialize};

/// Origin of an intercepted RAGE game or UI event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventSource {
    ScriptAiQueue,
    PedIntelligenceAddEvent,
    ShockingEventsAddEvent,
    UiEvents,
    CustomInjected,
}

/// Normalized RAGE event record intercepted or injected across `backlot-native`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterceptedGameEvent {
    pub tick: TickId,
    pub source: EventSource,
    pub event_type_hash: u32,
    pub source_actor: Option<EntityHandle>,
    pub target_actor: Option<EntityHandle>,
    pub world_pos: [f32; 3],
    pub radius_m: f32,
    pub payload_u64: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EventInterceptionDecision {
    Allow,
    Rewrite(InterceptedGameEvent),
    Drop,
}

/// Priority-ordered rule evaluated by [`EventInterceptionPipeline`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventInterceptionRule {
    pub rule_id: String,
    pub priority: i32,
    pub source_filter: Option<EventSource>,
    pub event_type_hash: Option<u32>,
    pub target_actor: Option<EntityHandle>,
    pub drop: bool,
    pub rewrite_event_type: Option<u32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventInterceptionStats {
    pub seen: u64,
    pub allowed: u64,
    pub rewritten: u64,
    pub dropped: u64,
    pub injected: u64,
}

/// Deterministic event interception & rewriting pipeline used by `Rage9Bridge` / `RuntimeHost`.
#[derive(Debug, Default, Clone)]
pub struct EventInterceptionPipeline {
    rules: Vec<EventInterceptionRule>,
    stats: EventInterceptionStats,
}

impl EventInterceptionPipeline {
    pub fn add_rule(&mut self, rule: EventInterceptionRule) {
        self.rules.retain(|r| r.rule_id != rule.rule_id);
        self.rules.push(rule);
        self.rules.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.rule_id.cmp(&b.rule_id))
        });
    }

    pub fn remove_rule(&mut self, rule_id: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|r| r.rule_id != rule_id);
        self.rules.len() != before
    }

    pub fn rule_count(&self) -> usize {
        self.rules.len()
    }

    pub fn stats(&self) -> EventInterceptionStats {
        self.stats
    }

    pub fn record_injected(&mut self) {
        self.stats.injected = self.stats.injected.saturating_add(1);
    }

    /// Evaluate an incoming event against priority-ordered interception rules.
    pub fn evaluate(&mut self, ev: &InterceptedGameEvent) -> EventInterceptionDecision {
        self.stats.seen = self.stats.seen.saturating_add(1);
        for rule in &self.rules {
            if let Some(src) = rule.source_filter {
                if src != ev.source {
                    continue;
                }
            }
            if let Some(hash) = rule.event_type_hash {
                if hash != ev.event_type_hash {
                    continue;
                }
            }
            if let Some(target) = rule.target_actor {
                if ev.target_actor != Some(target) {
                    continue;
                }
            }
            if rule.drop {
                self.stats.dropped = self.stats.dropped.saturating_add(1);
                return EventInterceptionDecision::Drop;
            }
            if let Some(new_hash) = rule.rewrite_event_type {
                let mut cloned = ev.clone();
                cloned.event_type_hash = new_hash;
                self.stats.rewritten = self.stats.rewritten.saturating_add(1);
                return EventInterceptionDecision::Rewrite(cloned);
            }
        }
        self.stats.allowed = self.stats.allowed.saturating_add(1);
        EventInterceptionDecision::Allow
    }
}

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
