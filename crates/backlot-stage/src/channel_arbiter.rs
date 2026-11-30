//! Unified Keyed Channel Arbiter (integrated with `EntityLeaseRegistry` lifecycle).
//!
//! Consolidates composable keyed locks & flags (`control_lock`, `hud_hidden`, `fast_travel`,
//! `time_scale`, `combat_ignored`, `ambient_suspend`, `ai_flags`, `agency_flags`, `forbid_scene`,
//! `transform_pin`, `gravity_scale`, `invincible`) behind one owner/TTL/emergency-release model
//! so multiple plugins never clobber or soft-lock shared engine channels.

use std::collections::BTreeMap;

use backlot_bridge::{ActorStateFlags, EntityHandle, WorldSnapshot};
use serde::{Deserialize, Serialize};

use crate::lease::EmergencyReleaseMask;

/// Standardized actor agency / restraint bitmask (`agency_flags` channel).
pub mod agency_flags {
    pub const HANDS_BOUND: u64 = 1 << 0;
    pub const GAGGED: u64 = 1 << 1;
    pub const BLINDFOLDED: u64 = 1 << 2;
    pub const SURRENDERED: u64 = 1 << 3;
    pub const ESCORTED: u64 = 1 << 4;
    pub const IMMOBILIZED: u64 = 1 << 5;
    pub const UNCONSCIOUS: u64 = 1 << 6;
}

/// Standardized player control-group lock bitmask (`control_lock` channel).
pub mod control_lock {
    pub const MOVE: u64 = 1 << 0;
    pub const COMBAT: u64 = 1 << 1;
    pub const WEAPON_WHEEL: u64 = 1 << 2;
    pub const VEHICLE_ENTRY: u64 = 1 << 3;
    pub const CAMERA: u64 = 1 << 4;
    pub const UI: u64 = 1 << 5;
}

/// Standardized AI reaction override bitmask (`ai_flags` channel).
pub mod ai_flags {
    pub const IGNORE_FLEE: u64 = 1 << 0;
    pub const IGNORE_COMBAT: u64 = 1 << 1;
    pub const BLOCK_CHATTER: u64 = 1 << 2;
    pub const KEEP_TASK: u64 = 1 << 3;
}

/// Standardized arc-level ambient-mod suspension bitmask (`ambient_suspend` channel).
pub mod ambient_suspend {
    pub const WITNESSES: u64 = 1 << 0;
    pub const AUTONOMOUS_SCENES: u64 = 1 << 1;
    pub const SURVIVAL_DECAY: u64 = 1 << 2;
    pub const RANDOM_EVENTS: u64 = 1 << 3;
    pub const ALL: u64 = WITNESSES | AUTONOMOUS_SCENES | SURVIVAL_DECAY | RANDOM_EVENTS;
}

/// Arbitrated engine channel kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    ControlLock,
    HudHidden,
    FastTravel,
    TimeScale,
    CombatIgnored,
    AmbientSuspend,
    AiFlags,
    AgencyFlags,
    ForbidScene,
    TransformPin,
    GravityScale,
    Invincible,
}

impl ChannelKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ControlLock => "control_lock",
            Self::HudHidden => "hud_hidden",
            Self::FastTravel => "fast_travel",
            Self::TimeScale => "time_scale",
            Self::CombatIgnored => "combat_ignored",
            Self::AmbientSuspend => "ambient_suspend",
            Self::AiFlags => "ai_flags",
            Self::AgencyFlags => "agency_flags",
            Self::ForbidScene => "forbid_scene",
            Self::TransformPin => "transform_pin",
            Self::GravityScale => "gravity_scale",
            Self::Invincible => "invincible",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "control_lock" => Some(Self::ControlLock),
            "hud_hidden" => Some(Self::HudHidden),
            "fast_travel" => Some(Self::FastTravel),
            "time_scale" => Some(Self::TimeScale),
            "combat_ignored" => Some(Self::CombatIgnored),
            "ambient_suspend" => Some(Self::AmbientSuspend),
            "ai_flags" => Some(Self::AiFlags),
            "agency_flags" => Some(Self::AgencyFlags),
            "forbid_scene" => Some(Self::ForbidScene),
            "transform_pin" => Some(Self::TransformPin),
            "gravity_scale" => Some(Self::GravityScale),
            "invincible" => Some(Self::Invincible),
            _ => None,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::ControlLock),
            1 => Some(Self::HudHidden),
            2 => Some(Self::FastTravel),
            3 => Some(Self::TimeScale),
            4 => Some(Self::CombatIgnored),
            5 => Some(Self::AmbientSuspend),
            6 => Some(Self::AiFlags),
            7 => Some(Self::AgencyFlags),
            8 => Some(Self::ForbidScene),
            9 => Some(Self::TransformPin),
            10 => Some(Self::GravityScale),
            11 => Some(Self::Invincible),
            _ => None,
        }
    }

    pub const fn as_u8(self) -> u8 {
        match self {
            Self::ControlLock => 0,
            Self::HudHidden => 1,
            Self::FastTravel => 2,
            Self::TimeScale => 3,
            Self::CombatIgnored => 4,
            Self::AmbientSuspend => 5,
            Self::AiFlags => 6,
            Self::AgencyFlags => 7,
            Self::ForbidScene => 8,
            Self::TransformPin => 9,
            Self::GravityScale => 10,
            Self::Invincible => 11,
        }
    }
}

/// Target scope of a channel assertion (`World` or a specific `Actor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ChannelTarget {
    World,
    Actor(EntityHandle),
}

/// Value asserted onto an arbitrated channel.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ChannelValue {
    Bool(bool),
    Mask(u64),
    Float(f32),
}

/// Active keyed channel claim owned by a plugin.
#[derive(Debug, Clone, PartialEq)]
pub struct ChannelClaim {
    pub target: ChannelTarget,
    pub channel: ChannelKind,
    pub owner_id: u64,
    pub key: String,
    pub value: ChannelValue,
    pub priority: i32,
    pub ttl_remaining_sec: Option<f32>,
    pub emergency_release: EmergencyReleaseMask,
}

/// Deterministic, owner-scoped, TTL-bounded channel arbiter.
#[derive(Debug, Default, Clone)]
pub struct ChannelArbiter {
    claims: BTreeMap<(ChannelTarget, ChannelKind, u64, String), ChannelClaim>,
}

impl ChannelArbiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_count(&self) -> usize {
        self.claims.len()
    }

    /// Acquire or update a keyed channel claim.
    #[allow(clippy::too_many_arguments)]
    pub fn acquire(
        &mut self,
        target: ChannelTarget,
        channel: ChannelKind,
        owner_id: u64,
        key: impl Into<String>,
        value: ChannelValue,
        priority: i32,
        ttl_sec: Option<f32>,
        emergency_release: EmergencyReleaseMask,
    ) -> bool {
        let key = key.into();
        if key.is_empty() || key.len() > 128 {
            return false;
        }
        if let ChannelTarget::Actor(h) = target {
            if !h.is_valid() {
                return false;
            }
        }
        if let ChannelValue::Float(v) = value {
            if !v.is_finite() {
                return false;
            }
        }
        if let Some(ttl) = ttl_sec {
            if !ttl.is_finite() || ttl <= 0.0 {
                return false;
            }
        }

        let map_key = (target, channel, owner_id, key.clone());
        self.claims.insert(
            map_key,
            ChannelClaim {
                target,
                channel,
                owner_id,
                key,
                value,
                priority,
                ttl_remaining_sec: ttl_sec,
                emergency_release,
            },
        );
        true
    }

    /// Release a single keyed channel claim.
    pub fn release(
        &mut self,
        target: ChannelTarget,
        channel: ChannelKind,
        owner_id: u64,
        key: &str,
    ) -> bool {
        self.claims
            .remove(&(target, channel, owner_id, key.to_string()))
            .is_some()
    }

    /// Release all channel claims owned by an unloaded or disabled plugin.
    pub fn release_owner(&mut self, owner_id: u64) -> usize {
        let before = self.claims.len();
        self.claims.retain(|(_, _, owner, _), _| *owner != owner_id);
        before - self.claims.len()
    }

    /// Release all claims attached to a specific actor (e.g. despawn).
    pub fn clear_actor(&mut self, actor: EntityHandle) -> usize {
        let before = self.claims.len();
        self.claims
            .retain(|(t, _, _, _), _| *t != ChannelTarget::Actor(actor));
        before - self.claims.len()
    }

    /// Advance TTLs and enforce emergency release masks against `world`.
    pub fn tick(&mut self, dt_sec: f32, world: &WorldSnapshot) -> usize {
        let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec
        } else {
            0.0
        };
        let before = self.claims.len();
        self.claims.retain(|_, claim| {
            if let Some(ttl) = claim.ttl_remaining_sec.as_mut() {
                *ttl -= dt;
                if *ttl <= 0.0 {
                    return false;
                }
            }
            if let ChannelTarget::Actor(handle) = claim.target {
                let actor = world.actors.iter().find(|a| a.handle == handle);
                match actor {
                    None => {
                        if claim
                            .emergency_release
                            .contains(EmergencyReleaseMask::DESPAWNED)
                        {
                            return false;
                        }
                    }
                    Some(a) => {
                        let mask = claim.emergency_release;
                        if (mask.contains(EmergencyReleaseMask::DEAD)
                            && a.flags.contains(ActorStateFlags::DEAD))
                            || (mask.contains(EmergencyReleaseMask::DOWNED)
                                && a.flags.contains(ActorStateFlags::DOWNED))
                            || (mask.contains(EmergencyReleaseMask::RAGDOLL)
                                && a.flags.contains(ActorStateFlags::RAGDOLL))
                            || (mask.contains(EmergencyReleaseMask::IN_COMBAT)
                                && a.flags.contains(ActorStateFlags::IN_COMBAT))
                            || (mask.contains(EmergencyReleaseMask::IN_VEHICLE)
                                && a.flags.contains(ActorStateFlags::IN_VEHICLE))
                        {
                            return false;
                        }
                    }
                }
            }
            true
        });
        before - self.claims.len()
    }

    /// OR-compose all boolean claims on `(target, channel)` (returns `default_val` if empty).
    pub fn query_bool(
        &self,
        target: ChannelTarget,
        channel: ChannelKind,
        default_val: bool,
    ) -> bool {
        let mut any = false;
        let mut acc = false;
        for claim in self
            .claims
            .values()
            .filter(|c| c.target == target && c.channel == channel)
        {
            any = true;
            match claim.value {
                ChannelValue::Bool(b) => acc |= b,
                ChannelValue::Mask(m) => acc |= m != 0,
                ChannelValue::Float(v) => acc |= v != 0.0,
            }
        }
        if any {
            acc
        } else {
            default_val
        }
    }

    /// Bitwise OR-compose all bitmask claims on `(target, channel)`.
    pub fn query_mask(&self, target: ChannelTarget, channel: ChannelKind) -> u64 {
        let mut acc = 0u64;
        for claim in self
            .claims
            .values()
            .filter(|c| c.target == target && c.channel == channel)
        {
            match claim.value {
                ChannelValue::Mask(m) => acc |= m,
                ChannelValue::Bool(true) => acc |= 1,
                _ => {}
            }
        }
        acc
    }

    /// Resolve minimum scalar value (e.g. `TimeScale` / `GravityScale`) clamped to `[min_v, max_v]`,
    /// returning `default_val` when no claims exist.
    pub fn query_min_f32(
        &self,
        target: ChannelTarget,
        channel: ChannelKind,
        default_val: f32,
        min_v: f32,
        max_v: f32,
    ) -> f32 {
        let mut best: Option<f32> = None;
        for claim in self
            .claims
            .values()
            .filter(|c| c.target == target && c.channel == channel)
        {
            if let ChannelValue::Float(v) = claim.value {
                let clamped = v.clamp(min_v, max_v);
                best = Some(match best {
                    Some(prev) => prev.min(clamped),
                    None => clamped,
                });
            }
        }
        best.unwrap_or(default_val)
    }

    /// Resolve effective control lock mask for `player`, automatically projecting
    /// `AgencyFlags` restraints (`HANDS_BOUND`, `IMMOBILIZED`, `UNCONSCIOUS`) onto controls.
    pub fn effective_control_lock(&self, player: Option<EntityHandle>) -> u64 {
        let mut mask = self.query_mask(ChannelTarget::World, ChannelKind::ControlLock);
        if let Some(p) = player {
            mask |= self.query_mask(ChannelTarget::Actor(p), ChannelKind::ControlLock);
            let agency = self.query_mask(ChannelTarget::Actor(p), ChannelKind::AgencyFlags);
            if (agency & agency_flags::HANDS_BOUND) != 0 {
                mask |= control_lock::COMBAT
                    | control_lock::WEAPON_WHEEL
                    | control_lock::VEHICLE_ENTRY;
            }
            if (agency & agency_flags::IMMOBILIZED) != 0 {
                mask |= control_lock::MOVE | control_lock::COMBAT | control_lock::VEHICLE_ENTRY;
            }
            if (agency & agency_flags::UNCONSCIOUS) != 0 {
                mask |= control_lock::MOVE
                    | control_lock::COMBAT
                    | control_lock::WEAPON_WHEEL
                    | control_lock::VEHICLE_ENTRY
                    | control_lock::UI;
            }
        }
        mask
    }

    /// Resolve effective world time scale (`0.05..=2.0`, default `1.0`).
    pub fn effective_time_scale(&self) -> f32 {
        self.query_min_f32(ChannelTarget::World, ChannelKind::TimeScale, 1.0, 0.05, 2.0)
    }

    /// Total number of active channel claims across all targets.
    pub fn claim_count(&self) -> usize {
        self.claims.len()
    }

    /// Number of active channel claims on `(target, channel)`.
    pub fn claim_count_for(&self, target: ChannelTarget, channel: ChannelKind) -> usize {
        self.claims
            .values()
            .filter(|c| c.target == target && c.channel == channel)
            .count()
    }

    /// Returns `true` if any active `AmbientSuspend` claim covers `mask` bits.
    pub fn is_ambient_suspended(&self, mask: u64) -> bool {
        let active = self.query_mask(ChannelTarget::World, ChannelKind::AmbientSuspend);
        (active & mask) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_arbiter_composes_locks_projects_agency_and_cleans_up_on_unload() {
        let mut arbiter = ChannelArbiter::new();
        let player = EntityHandle::new(1, 1);

        // Two plugins assert time_scale: minimum wins, releasing restores cleanly.
        assert!(arbiter.acquire(
            ChannelTarget::World,
            ChannelKind::TimeScale,
            10,
            "parry_slowmo",
            ChannelValue::Float(0.35),
            0,
            Some(2.0),
            EmergencyReleaseMask::empty(),
        ));
        assert!(arbiter.acquire(
            ChannelTarget::World,
            ChannelKind::TimeScale,
            20,
            "bullet_time",
            ChannelValue::Float(0.20),
            0,
            None,
            EmergencyReleaseMask::empty(),
        ));
        assert!((arbiter.effective_time_scale() - 0.20).abs() < 1e-5);

        // AgencyFlags::HANDS_BOUND automatically projects combat/weapon_wheel/vehicle locks.
        assert!(arbiter.acquire(
            ChannelTarget::Actor(player),
            ChannelKind::AgencyFlags,
            10,
            "cuffs",
            ChannelValue::Mask(agency_flags::HANDS_BOUND),
            0,
            None,
            EmergencyReleaseMask::DEAD,
        ));
        let eff = arbiter.effective_control_lock(Some(player));
        assert_ne!(eff & control_lock::COMBAT, 0);
        assert_ne!(eff & control_lock::WEAPON_WHEEL, 0);
        assert_eq!(eff & control_lock::MOVE, 0);

        // Arc-level ambient suspend works cleanly.
        assert!(arbiter.acquire(
            ChannelTarget::World,
            ChannelKind::AmbientSuspend,
            10,
            "defeat_arc",
            ChannelValue::Mask(ambient_suspend::WITNESSES | ambient_suspend::AUTONOMOUS_SCENES),
            0,
            None,
            EmergencyReleaseMask::empty(),
        ));
        assert!(arbiter.is_ambient_suspended(ambient_suspend::WITNESSES));
        assert!(!arbiter.is_ambient_suspended(ambient_suspend::SURVIVAL_DECAY));

        // Unloading plugin 10 releases all of its claims cleanly without touching plugin 20.
        assert_eq!(arbiter.release_owner(10), 3);
        assert_eq!(arbiter.effective_control_lock(Some(player)), 0);
        assert!(!arbiter.is_ambient_suspended(ambient_suspend::ALL));
        assert!((arbiter.effective_time_scale() - 0.20).abs() < 1e-5);

        assert_eq!(arbiter.release_owner(20), 1);
        assert!((arbiter.effective_time_scale() - 1.0).abs() < 1e-5);
    }
}
