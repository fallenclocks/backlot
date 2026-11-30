//! 4-Layer Channel-Masked Facial Mixer with Mouth Arbitration.
//!
//! Layers (lowest to highest priority):
//! 0. `BaseExpression` — ambient mood/status baseline
//! 1. `DialogueSpeech` — lip-sync / voice-over / speech mouth channel
//! 2. `SceneOverride`  — scene-authored facial expression curves
//! 3. `ReactiveMicro`  — transient pain/flinch/effort micro-expressions
//!
//! Mouth arbitration ensures active `DialogueSpeech` or an explicit mouth claim
//! (e.g. corridor contact or gag restraint) suppresses conflicting mouth-channel
//! morphs from lower-priority layers without clobbering eyes/brows/cheeks.

use std::collections::BTreeMap;

use backlot_bridge::{hash_canonical_str, EntityHandle, SceneCommand};
use serde::{Deserialize, Serialize};

/// Channel bitmask selecting which facial sub-regions a layer drives.
pub mod facial_channel {
    pub const EYES: u32 = 1 << 0;
    pub const BROWS: u32 = 1 << 1;
    pub const MOUTH: u32 = 1 << 2;
    pub const CHEEKS: u32 = 1 << 3;
    pub const JAW: u32 = 1 << 4;
    pub const ALL: u32 = EYES | BROWS | MOUTH | CHEEKS | JAW;
}

/// Four priority-ordered facial expression layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum FacialLayer {
    BaseExpression = 0,
    DialogueSpeech = 1,
    SceneOverride = 2,
    ReactiveMicro = 3,
}

impl FacialLayer {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::BaseExpression),
            1 => Some(Self::DialogueSpeech),
            2 => Some(Self::SceneOverride),
            3 => Some(Self::ReactiveMicro),
            _ => None,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "base" | "base_expression" => Some(Self::BaseExpression),
            "dialogue" | "speech" | "dialogue_speech" => Some(Self::DialogueSpeech),
            "scene" | "scene_override" => Some(Self::SceneOverride),
            "reactive" | "micro" | "reactive_micro" => Some(Self::ReactiveMicro),
            _ => None,
        }
    }
}

/// Single active facial layer entry on an actor.
#[derive(Debug, Clone, PartialEq)]
pub struct FacialLayerEntry {
    pub expression: String,
    pub expression_hash: u64,
    pub channel_mask: u32,
    pub weight: f32,
    pub ttl_remaining_sec: Option<f32>,
}

/// Resolved per-layer blend emitted by [`FacialMixer::evaluate_actor`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedFacialBlend {
    pub layer: FacialLayer,
    pub expression: String,
    pub expression_hash: u64,
    pub effective_channel_mask: u32,
    pub weight: f32,
}

/// Per-actor 4-layer facial mixer with explicit mouth arbitration.
#[derive(Debug, Clone, Default)]
pub struct FacialMixer {
    layers: BTreeMap<(EntityHandle, FacialLayer), FacialLayerEntry>,
    /// Actors with an exclusive mouth lock (e.g., gag restraint or active corridor contact).
    mouth_locks: BTreeMap<EntityHandle, String>,
}

impl FacialMixer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_layer(
        &mut self,
        actor: EntityHandle,
        layer: FacialLayer,
        expression: impl Into<String>,
        channel_mask: u32,
        weight: f32,
        ttl_sec: Option<f32>,
    ) -> bool {
        let expression = expression.into();
        if !actor.is_valid()
            || expression.is_empty()
            || !weight.is_finite()
            || ttl_sec.is_some_and(|t| !t.is_finite() || t <= 0.0)
        {
            return false;
        }
        let mask = channel_mask & facial_channel::ALL;
        if mask == 0 {
            return false;
        }
        let expression_hash = hash_canonical_str(&expression);
        self.layers.insert(
            (actor, layer),
            FacialLayerEntry {
                expression,
                expression_hash,
                channel_mask: mask,
                weight: weight.clamp(0.0, 1.0),
                ttl_remaining_sec: ttl_sec,
            },
        );
        true
    }

    pub fn clear_layer(&mut self, actor: EntityHandle, layer: FacialLayer) -> bool {
        self.layers.remove(&(actor, layer)).is_some()
    }

    pub fn clear_actor(&mut self, actor: EntityHandle) {
        self.layers.retain(|(a, _), _| *a != actor);
        self.mouth_locks.remove(&actor);
    }

    /// Lock or unlock `actor`'s mouth/jaw channels for an exclusive claim (corridor contact or gag).
    pub fn set_mouth_lock(&mut self, actor: EntityHandle, reason: Option<String>) {
        if !actor.is_valid() {
            return;
        }
        match reason {
            Some(r) if !r.is_empty() => {
                self.mouth_locks.insert(actor, r);
            }
            _ => {
                self.mouth_locks.remove(&actor);
            }
        }
    }

    pub fn tick(&mut self, dt_sec: f32) {
        if !dt_sec.is_finite() || dt_sec <= 0.0 {
            return;
        }
        self.layers.retain(|_, entry| {
            if let Some(ttl) = entry.ttl_remaining_sec.as_mut() {
                *ttl -= dt_sec;
                *ttl > 0.0
            } else {
                true
            }
        });
    }

    /// Evaluate effective channel masks for `actor` from highest to lowest priority,
    /// enforcing mouth arbitration across speech/scene/base layers and external mouth locks.
    pub fn evaluate_actor(&self, actor: EntityHandle) -> Vec<ResolvedFacialBlend> {
        let mut occupied_channels = 0u32;
        if self.mouth_locks.contains_key(&actor) {
            occupied_channels |= facial_channel::MOUTH | facial_channel::JAW;
        }

        // Priority order: ReactiveMicro -> SceneOverride -> DialogueSpeech -> BaseExpression,
        // EXCEPT DialogueSpeech always wins MOUTH/JAW over SceneOverride unless mouth-locked.
        let speech_claims_mouth = !self.mouth_locks.contains_key(&actor)
            && self
                .layers
                .get(&(actor, FacialLayer::DialogueSpeech))
                .is_some_and(|e| {
                    e.weight > 0.01
                        && (e.channel_mask & (facial_channel::MOUTH | facial_channel::JAW)) != 0
                });

        let mut out = Vec::new();
        for layer in [
            FacialLayer::ReactiveMicro,
            FacialLayer::SceneOverride,
            FacialLayer::DialogueSpeech,
            FacialLayer::BaseExpression,
        ] {
            let Some(entry) = self.layers.get(&(actor, layer)) else {
                continue;
            };
            if entry.weight <= 0.001 {
                continue;
            }
            let mut effective = entry.channel_mask & !occupied_channels;
            if layer == FacialLayer::SceneOverride && speech_claims_mouth {
                effective &= !(facial_channel::MOUTH | facial_channel::JAW);
            }
            if effective == 0 {
                continue;
            }
            occupied_channels |= effective;
            out.push(ResolvedFacialBlend {
                layer,
                expression: entry.expression.clone(),
                expression_hash: entry.expression_hash,
                effective_channel_mask: effective,
                weight: entry.weight,
            });
        }
        out
    }

    /// Emit `SceneCommand::ApplyFacialBlend` commands for all active actors.
    pub fn emit_commands(&self, out_cmds: &mut Vec<SceneCommand>) {
        let mut actors: Vec<EntityHandle> = self.layers.keys().map(|(a, _)| *a).collect();
        actors.sort();
        actors.dedup();
        for actor in actors {
            for blend in self.evaluate_actor(actor) {
                out_cmds.push(SceneCommand::ApplyFacialBlend {
                    actor,
                    expression_hash: blend.expression_hash,
                    channel_mask: blend.effective_channel_mask,
                    weight: blend.weight,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facial_mixer_arbitrates_mouth_for_speech_and_mouth_locks() {
        let mut mixer = FacialMixer::new();
        let actor = EntityHandle::new(5, 1);

        assert!(mixer.set_layer(
            actor,
            FacialLayer::BaseExpression,
            "calm",
            facial_channel::ALL,
            0.5,
            None,
        ));
        assert!(mixer.set_layer(
            actor,
            FacialLayer::SceneOverride,
            "smile",
            facial_channel::ALL,
            0.9,
            None,
        ));
        assert!(mixer.set_layer(
            actor,
            FacialLayer::DialogueSpeech,
            "speak_viseme",
            facial_channel::MOUTH | facial_channel::JAW,
            1.0,
            Some(2.0),
        ));

        let blends = mixer.evaluate_actor(actor);
        let scene = blends
            .iter()
            .find(|b| b.layer == FacialLayer::SceneOverride)
            .unwrap();
        // SceneOverride keeps eyes/brows/cheeks while yielding mouth/jaw to DialogueSpeech!
        assert_eq!(
            scene.effective_channel_mask,
            facial_channel::EYES | facial_channel::BROWS | facial_channel::CHEEKS
        );
        let speech = blends
            .iter()
            .find(|b| b.layer == FacialLayer::DialogueSpeech)
            .unwrap();
        assert_eq!(
            speech.effective_channel_mask,
            facial_channel::MOUTH | facial_channel::JAW
        );

        // External mouth lock (e.g. gag / corridor) suppresses speech mouth cleanly.
        mixer.set_mouth_lock(actor, Some("corridor".into()));
        let locked = mixer.evaluate_actor(actor);
        assert!(!locked
            .iter()
            .any(|b| b.layer == FacialLayer::DialogueSpeech));

        // TTL reaping removes expired speech layer cleanly.
        mixer.set_mouth_lock(actor, None);
        mixer.tick(2.5);
        let after_ttl = mixer.evaluate_actor(actor);
        let scene_after = after_ttl
            .iter()
            .find(|b| b.layer == FacialLayer::SceneOverride)
            .unwrap();
        assert_eq!(scene_after.effective_channel_mask, facial_channel::ALL);
    }
}
