use serde::{Deserialize, Serialize};

use crate::types::{EntityHandle, TickId};

/// Origin of an intercepted RAGE game or UI event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventSource {
    ScriptAiQueue,
    PedIntelligenceAddEvent,
    ShockingEventsAddEvent,
    UiEvents,
    CustomInjected,
    DamagePipeline,
    MeleeContact,
    WeaponFire,
    EntityLifecycle,
}

/// Normalized RAGE event record intercepted or injected across Backlot.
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

/// Outcome of evaluating an [`InterceptedGameEvent`] through rules or plugins.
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

/// Telemetry counters recorded by [`EventInterceptionPipeline`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventInterceptionStats {
    pub seen: u64,
    pub allowed: u64,
    pub rewritten: u64,
    pub dropped: u64,
    pub injected: u64,
}

/// Deterministic event interception & rewriting pipeline used by bridges and `RuntimeHost`.
#[derive(Debug, Default, Clone)]
pub struct EventInterceptionPipeline {
    rules: Vec<EventInterceptionRule>,
    stats: EventInterceptionStats,
}

impl EventInterceptionPipeline {
    /// Insert or replace a rule by `rule_id`, maintaining descending priority order.
    pub fn add_rule(&mut self, rule: EventInterceptionRule) {
        self.rules.retain(|r| r.rule_id != rule.rule_id);
        self.rules.push(rule);
        self.rules.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then_with(|| a.rule_id.cmp(&b.rule_id))
        });
    }

    /// Remove a rule by `rule_id`. Returns `true` if a rule was removed.
    pub fn remove_rule(&mut self, rule_id: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|r| r.rule_id != rule_id);
        self.rules.len() != before
    }

    /// Remove all registered rules while preserving accumulated stats.
    pub fn clear_rules(&mut self) {
        self.rules.clear();
    }

    /// View active rules in priority order.
    pub fn rules(&self) -> &[EventInterceptionRule] {
        &self.rules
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

    /// Fold an external plugin mutable-hook verdict into pipeline stats after rule evaluation.
    pub fn record_plugin_verdict(&mut self, dropped: bool, rewritten: bool) {
        if dropped {
            self.stats.allowed = self.stats.allowed.saturating_sub(1);
            self.stats.dropped = self.stats.dropped.saturating_add(1);
        } else if rewritten {
            self.stats.allowed = self.stats.allowed.saturating_sub(1);
            self.stats.rewritten = self.stats.rewritten.saturating_add(1);
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipeline_evaluates_priority_drop_rewrite_and_plugin_verdict() {
        let mut pipe = EventInterceptionPipeline::default();
        pipe.add_rule(EventInterceptionRule {
            rule_id: "rewrite".into(),
            priority: 10,
            source_filter: Some(EventSource::DamagePipeline),
            event_type_hash: Some(0xAA),
            target_actor: None,
            drop: false,
            rewrite_event_type: Some(0xBB),
        });
        pipe.add_rule(EventInterceptionRule {
            rule_id: "drop_high".into(),
            priority: 20,
            source_filter: Some(EventSource::DamagePipeline),
            event_type_hash: Some(0xAA),
            target_actor: Some(EntityHandle::new(5, 1)),
            drop: true,
            rewrite_event_type: None,
        });

        let ev_drop = InterceptedGameEvent {
            tick: 1,
            source: EventSource::DamagePipeline,
            event_type_hash: 0xAA,
            source_actor: None,
            target_actor: Some(EntityHandle::new(5, 1)),
            world_pos: [0.0; 3],
            radius_m: 1.0,
            payload_u64: 0,
        };
        assert_eq!(pipe.evaluate(&ev_drop), EventInterceptionDecision::Drop);

        let mut ev_rw = ev_drop.clone();
        ev_rw.target_actor = Some(EntityHandle::new(6, 1));
        match pipe.evaluate(&ev_rw) {
            EventInterceptionDecision::Rewrite(out) => assert_eq!(out.event_type_hash, 0xBB),
            other => panic!("expected Rewrite, got {other:?}"),
        }

        let ev_allow = InterceptedGameEvent {
            tick: 2,
            source: EventSource::WeaponFire,
            event_type_hash: 0xCC,
            source_actor: None,
            target_actor: None,
            world_pos: [0.0; 3],
            radius_m: 1.0,
            payload_u64: 42,
        };
        assert_eq!(pipe.evaluate(&ev_allow), EventInterceptionDecision::Allow);
        pipe.record_plugin_verdict(true, false);
        assert_eq!(pipe.stats().seen, 3);
        assert_eq!(pipe.stats().dropped, 2);
        assert_eq!(pipe.stats().rewritten, 1);
        assert_eq!(pipe.stats().allowed, 0);
    }
}
