use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{ActorStateFlags, EntityHandle, SceneCommand, WorldSnapshot};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LeaseScope {
    ObserveOnly,
    GazeAndSpeech,
    UpperBodyGesture,
    FullBodyScene,
    VehicleSeat,
    Appearance,
    AiPackage,
}

impl LeaseScope {
    pub const fn requires_ambient_ai_lock(self) -> bool {
        matches!(self, Self::FullBodyScene | Self::VehicleSeat)
    }

    pub const fn conflicts_with(self, other: Self) -> bool {
        match (self, other) {
            (Self::ObserveOnly, _) | (_, Self::ObserveOnly) => false,
            (Self::FullBodyScene, _)
            | (_, Self::FullBodyScene)
            | (Self::VehicleSeat, _)
            | (_, Self::VehicleSeat) => true,
            (Self::AiPackage, Self::AiPackage) => true,
            (Self::GazeAndSpeech, Self::GazeAndSpeech) => true,
            (Self::UpperBodyGesture, Self::UpperBodyGesture) => true,
            (Self::Appearance, Self::Appearance) => true,
            (Self::GazeAndSpeech, Self::UpperBodyGesture)
            | (Self::UpperBodyGesture, Self::GazeAndSpeech)
            | (Self::Appearance, Self::GazeAndSpeech)
            | (Self::GazeAndSpeech, Self::Appearance)
            | (Self::Appearance, Self::UpperBodyGesture)
            | (Self::UpperBodyGesture, Self::Appearance)
            | (Self::AiPackage, Self::GazeAndSpeech)
            | (Self::GazeAndSpeech, Self::AiPackage)
            | (Self::AiPackage, Self::UpperBodyGesture)
            | (Self::UpperBodyGesture, Self::AiPackage)
            | (Self::AiPackage, Self::Appearance)
            | (Self::Appearance, Self::AiPackage) => false,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "observe_only" | "observe" => Some(Self::ObserveOnly),
            "gaze_and_speech" | "gaze" | "speech" => Some(Self::GazeAndSpeech),
            "upper_body_gesture" | "upper_body" => Some(Self::UpperBodyGesture),
            "full_body_scene" | "full_body" => Some(Self::FullBodyScene),
            "vehicle_seat" | "vehicle" => Some(Self::VehicleSeat),
            "appearance" => Some(Self::Appearance),
            "ai_package" | "schedule" => Some(Self::AiPackage),
            _ => None,
        }
    }

    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::ObserveOnly),
            1 => Some(Self::GazeAndSpeech),
            2 => Some(Self::UpperBodyGesture),
            3 => Some(Self::FullBodyScene),
            4 => Some(Self::VehicleSeat),
            5 => Some(Self::Appearance),
            6 => Some(Self::AiPackage),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EmergencyReleaseMask(u32);

impl EmergencyReleaseMask {
    pub const DEAD: Self = Self(1 << 0);
    pub const DOWNED: Self = Self(1 << 1);
    pub const RAGDOLL: Self = Self(1 << 2);
    pub const IN_COMBAT: Self = Self(1 << 3);
    pub const IN_VEHICLE: Self = Self(1 << 4);
    pub const DESPAWNED: Self = Self(1 << 5);

    pub const fn empty() -> Self {
        Self(0)
    }

    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & 0x3F)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl Default for EmergencyReleaseMask {
    fn default() -> Self {
        Self(
            Self::DEAD.0
                | Self::RAGDOLL.0
                | Self::IN_COMBAT.0
                | Self::DESPAWNED.0,
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EntityLease {
    pub lease_id: u64,
    pub entity: EntityHandle,
    pub owner_id: u64,
    pub scope: LeaseScope,
    pub priority: i32,
    pub ttl_remaining_sec: Option<f32>,
    pub emergency_release: EmergencyReleaseMask,
}

/// Guardrailed entity lease arbiter: plugins acquire scoped, TTL-bounded leases instead of
/// raw indefinite `SetAmbientAiLock` calls. Emits `SetAmbientAiLock` only on edge transitions.
#[derive(Debug)]
pub struct EntityLeaseRegistry {
    next_lease_id: u64,
    leases: BTreeMap<u64, EntityLease>,
    ai_locked_entities: BTreeSet<EntityHandle>,
}

impl Default for EntityLeaseRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl EntityLeaseRegistry {
    pub fn new() -> Self {
        Self {
            next_lease_id: 1,
            leases: BTreeMap::new(),
            ai_locked_entities: BTreeSet::new(),
        }
    }

    pub fn active_count(&self) -> usize {
        self.leases.len()
    }

    pub fn has_scope(&self, entity: EntityHandle, scope: LeaseScope) -> bool {
        self.leases
            .values()
            .any(|l| l.entity == entity && l.scope == scope)
    }

    pub fn leases_for(&self, entity: EntityHandle) -> Vec<&EntityLease> {
        self.leases
            .values()
            .filter(|l| l.entity == entity)
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn acquire(
        &mut self,
        entity: EntityHandle,
        owner_id: u64,
        scope: LeaseScope,
        priority: i32,
        ttl_sec: Option<f32>,
        emergency_release: EmergencyReleaseMask,
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Option<u64> {
        if !entity.is_valid() {
            return None;
        }
        if let Some(ttl) = ttl_sec {
            if !ttl.is_finite() || ttl <= 0.0 {
                return None;
            }
        }

        // Check conflicting leases; reject if any existing conflicting lease has >= priority.
        let mut to_evict = Vec::new();
        for (&lid, existing) in &self.leases {
            if existing.entity == entity && existing.scope.conflicts_with(scope) {
                if existing.owner_id == owner_id && existing.scope == scope {
                    to_evict.push(lid);
                } else if existing.priority >= priority {
                    return None;
                } else {
                    to_evict.push(lid);
                }
            }
        }
        for lid in to_evict {
            self.leases.remove(&lid);
        }

        let lease_id = self.next_lease_id;
        self.next_lease_id += 1;
        self.leases.insert(
            lease_id,
            EntityLease {
                lease_id,
                entity,
                owner_id,
                scope,
                priority,
                ttl_remaining_sec: ttl_sec,
                emergency_release,
            },
        );
        self.sync_ai_lock_for(entity, &[], out_cmds);
        Some(lease_id)
    }

    pub fn release(&mut self, lease_id: u64, out_cmds: &mut Vec<SceneCommand>) -> bool {
        let Some(removed) = self.leases.remove(&lease_id) else {
            return false;
        };
        self.sync_ai_lock_for(removed.entity, &[], out_cmds);
        true
    }

    pub fn release_owner(&mut self, owner_id: u64, out_cmds: &mut Vec<SceneCommand>) -> usize {
        let matching: Vec<(u64, EntityHandle)> = self
            .leases
            .iter()
            .filter(|(_, l)| l.owner_id == owner_id)
            .map(|(&lid, l)| (lid, l.entity))
            .collect();
        let count = matching.len();
        let mut touched = BTreeSet::new();
        for (lid, entity) in matching {
            self.leases.remove(&lid);
            touched.insert(entity);
        }
        for entity in touched {
            self.sync_ai_lock_for(entity, &[], out_cmds);
        }
        count
    }

    pub fn clear_all(&mut self, out_cmds: &mut Vec<SceneCommand>) -> usize {
        let count = self.leases.len();
        let touched: BTreeSet<EntityHandle> = self.leases.values().map(|l| l.entity).collect();
        self.leases.clear();
        for entity in touched {
            self.sync_ai_lock_for(entity, &[], out_cmds);
        }
        count
    }

    pub fn tick(
        &mut self,
        world: &WorldSnapshot,
        active_scene_actors: &[EntityHandle],
        out_cmds: &mut Vec<SceneCommand>,
    ) -> Vec<EntityLease> {
        let dt = if world.delta_sec.is_finite() && world.delta_sec > 0.0 {
            world.delta_sec
        } else {
            0.0
        };

        let mut expired_ids = Vec::new();
        for (&lid, lease) in &mut self.leases {
            let actor_snap = world.actors.iter().find(|a| a.handle == lease.entity);
            let emergency_hit = match actor_snap {
                None => lease.emergency_release.contains(EmergencyReleaseMask::DESPAWNED),
                Some(a) => {
                    (lease.emergency_release.contains(EmergencyReleaseMask::DEAD)
                        && a.flags.contains(ActorStateFlags::DEAD))
                        || (lease.emergency_release.contains(EmergencyReleaseMask::DOWNED)
                            && a.flags.contains(ActorStateFlags::DOWNED))
                        || (lease.emergency_release.contains(EmergencyReleaseMask::RAGDOLL)
                            && a.flags.contains(ActorStateFlags::RAGDOLL))
                        || (lease.emergency_release.contains(EmergencyReleaseMask::IN_COMBAT)
                            && a.flags.contains(ActorStateFlags::IN_COMBAT))
                        || (lease.emergency_release.contains(EmergencyReleaseMask::IN_VEHICLE)
                            && a.flags.contains(ActorStateFlags::IN_VEHICLE))
                }
            };
            if emergency_hit {
                expired_ids.push(lid);
                continue;
            }
            if let Some(ttl) = &mut lease.ttl_remaining_sec {
                *ttl -= dt;
                if *ttl <= 0.0 {
                    expired_ids.push(lid);
                }
            }
        }

        let mut released = Vec::with_capacity(expired_ids.len());
        let mut touched = BTreeSet::new();
        for lid in expired_ids {
            if let Some(lease) = self.leases.remove(&lid) {
                touched.insert(lease.entity);
                released.push(lease);
            }
        }
        for entity in touched {
            self.sync_ai_lock_for(entity, active_scene_actors, out_cmds);
        }
        released
    }

    fn sync_ai_lock_for(
        &mut self,
        entity: EntityHandle,
        active_scene_actors: &[EntityHandle],
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        let desired_locked = self
            .leases
            .values()
            .any(|l| l.entity == entity && l.scope.requires_ambient_ai_lock());
        let was_locked = self.ai_locked_entities.contains(&entity);
        if desired_locked && !was_locked {
            self.ai_locked_entities.insert(entity);
            out_cmds.push(SceneCommand::SetAmbientAiLock {
                actor: entity,
                locked: true,
            });
        } else if !desired_locked && was_locked {
            self.ai_locked_entities.remove(&entity);
            if !active_scene_actors.contains(&entity) {
                out_cmds.push(SceneCommand::SetAmbientAiLock {
                    actor: entity,
                    locked: false,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_scope_coexistence_and_conflicts() {
        assert_eq!(LeaseScope::from_name("appearance"), Some(LeaseScope::Appearance));
        assert_eq!(LeaseScope::from_u8(5), Some(LeaseScope::Appearance));
        assert!(!LeaseScope::Appearance.requires_ambient_ai_lock());

        assert!(LeaseScope::Appearance.conflicts_with(LeaseScope::Appearance));
        assert!(LeaseScope::Appearance.conflicts_with(LeaseScope::FullBodyScene));
        assert!(LeaseScope::FullBodyScene.conflicts_with(LeaseScope::Appearance));
        assert!(LeaseScope::Appearance.conflicts_with(LeaseScope::VehicleSeat));
        assert!(LeaseScope::VehicleSeat.conflicts_with(LeaseScope::Appearance));

        assert!(!LeaseScope::Appearance.conflicts_with(LeaseScope::ObserveOnly));
        assert!(!LeaseScope::ObserveOnly.conflicts_with(LeaseScope::Appearance));
        assert!(!LeaseScope::Appearance.conflicts_with(LeaseScope::GazeAndSpeech));
        assert!(!LeaseScope::GazeAndSpeech.conflicts_with(LeaseScope::Appearance));
        assert!(!LeaseScope::Appearance.conflicts_with(LeaseScope::UpperBodyGesture));
        assert!(!LeaseScope::UpperBodyGesture.conflicts_with(LeaseScope::Appearance));

        let mut reg = EntityLeaseRegistry::new();
        let mut cmds = Vec::new();
        let actor = EntityHandle::new(42, 1);
        let l1 = reg.acquire(
            actor,
            1,
            LeaseScope::Appearance,
            10,
            Some(5.0),
            EmergencyReleaseMask::default(),
            &mut cmds,
        );
        let l2 = reg.acquire(
            actor,
            2,
            LeaseScope::GazeAndSpeech,
            10,
            Some(5.0),
            EmergencyReleaseMask::default(),
            &mut cmds,
        );
        let l3 = reg.acquire(
            actor,
            3,
            LeaseScope::UpperBodyGesture,
            10,
            Some(5.0),
            EmergencyReleaseMask::default(),
            &mut cmds,
        );
        assert!(l1.is_some());
        assert!(l2.is_some());
        assert!(l3.is_some());
        assert!(cmds.is_empty(), "none of these scopes lock ambient AI");

        // Same-priority Appearance from another owner is rejected.
        let l4 = reg.acquire(
            actor,
            4,
            LeaseScope::Appearance,
            10,
            Some(5.0),
            EmergencyReleaseMask::default(),
            &mut cmds,
        );
        assert!(l4.is_none());
    }
}
