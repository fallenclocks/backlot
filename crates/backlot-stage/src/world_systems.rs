//! Sprint B World Systems:
//! - Stackable per-actor `DecalRegistry` with TTL decay, swim-cleaning, and RAGE wetness/sweat/dirt scalars
//! - Per-container `StashRegistry` for item/weapon/cash handoffs
//! - Spatial `ZoneRegistry` for enter/exit trigger volumes

use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{ActorStateFlags, EntityHandle, WorldSnapshot};
use serde::{Deserialize, Serialize};

pub const MAX_DECALS_PER_ACTOR: usize = 32;
pub const MAX_STASH_CONTAINERS: usize = 64;
pub const MAX_ITEMS_PER_STASH: usize = 128;
pub const MAX_ZONES: usize = 128;

/// Native RAGE-aligned actor surface scalars (`0.0..=1.0`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SurfaceScalars {
    pub wetness: f32,
    pub sweat: f32,
    pub dirt: f32,
}

/// Active stacked decal entry on an actor's body zone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecalEntry {
    pub decal_id: String,
    pub zone_tag: String,
    pub opacity: f32,
    pub stacks: u32,
    pub ttl_remaining_sec: Option<f32>,
    pub wash_in_water: bool,
}

/// Tracks stackable decals and surface wetness/sweat/dirt scalars per actor.
#[derive(Debug, Clone, Default)]
pub struct DecalRegistry {
    decals: BTreeMap<EntityHandle, Vec<DecalEntry>>,
    surfaces: BTreeMap<EntityHandle, SurfaceScalars>,
}

impl DecalRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply_decal(
        &mut self,
        actor: EntityHandle,
        decal_id: impl Into<String>,
        zone_tag: impl Into<String>,
        opacity: f32,
        ttl_sec: Option<f32>,
        wash_in_water: bool,
    ) -> bool {
        let decal_id = decal_id.into();
        let zone_tag = zone_tag.into();
        if !actor.is_valid()
            || decal_id.is_empty()
            || zone_tag.is_empty()
            || !opacity.is_finite()
            || ttl_sec.is_some_and(|t| !t.is_finite() || t <= 0.0)
        {
            return false;
        }
        let clamped_opacity = opacity.clamp(0.0, 1.0);
        let list = self.decals.entry(actor).or_default();
        if let Some(existing) = list
            .iter_mut()
            .find(|d| d.decal_id == decal_id && d.zone_tag == zone_tag)
        {
            existing.stacks = existing.stacks.saturating_add(1);
            existing.opacity = (existing.opacity + clamped_opacity * 0.5).clamp(0.0, 1.0);
            if let Some(ttl) = ttl_sec {
                existing.ttl_remaining_sec = Some(
                    existing
                        .ttl_remaining_sec
                        .map_or(ttl, |prev| prev.max(ttl)),
                );
            }
            existing.wash_in_water = wash_in_water;
            return true;
        }
        if list.len() >= MAX_DECALS_PER_ACTOR {
            list.remove(0);
        }
        list.push(DecalEntry {
            decal_id,
            zone_tag,
            opacity: clamped_opacity,
            stacks: 1,
            ttl_remaining_sec: ttl_sec,
            wash_in_water,
        });
        true
    }

    pub fn clear_decals(&mut self, actor: EntityHandle, zone_filter: Option<&str>) -> usize {
        let Some(list) = self.decals.get_mut(&actor) else {
            return 0;
        };
        let before = list.len();
        if let Some(zone) = zone_filter {
            list.retain(|d| d.zone_tag != zone);
        } else {
            list.clear();
        }
        before - list.len()
    }

    pub fn get_decals(&self, actor: EntityHandle) -> &[DecalEntry] {
        self.decals.get(&actor).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn set_surface_scalars(
        &mut self,
        actor: EntityHandle,
        wetness: Option<f32>,
        sweat: Option<f32>,
        dirt: Option<f32>,
    ) -> bool {
        if !actor.is_valid() {
            return false;
        }
        let entry = self.surfaces.entry(actor).or_default();
        if let Some(w) = wetness {
            if w.is_finite() {
                entry.wetness = w.clamp(0.0, 1.0);
            }
        }
        if let Some(s) = sweat {
            if s.is_finite() {
                entry.sweat = s.clamp(0.0, 1.0);
            }
        }
        if let Some(d) = dirt {
            if d.is_finite() {
                entry.dirt = d.clamp(0.0, 1.0);
            }
        }
        true
    }

    pub fn get_surface_scalars(&self, actor: EntityHandle) -> SurfaceScalars {
        self.surfaces.get(&actor).copied().unwrap_or_default()
    }

    /// Decay decal TTLs and automatically wash water-soluble decals + boost wetness
    /// when an actor has `ActorStateFlags::SWIMMING`.
    pub fn tick(&mut self, dt_sec: f32, world: &WorldSnapshot) {
        let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec
        } else {
            0.0
        };
        let swimming: BTreeSet<EntityHandle> = world
            .actors
            .iter()
            .filter(|a| a.flags.contains(ActorStateFlags::SWIMMING))
            .map(|a| a.handle)
            .collect();

        for &actor in &swimming {
            let s = self.surfaces.entry(actor).or_default();
            s.wetness = 1.0;
            s.dirt = (s.dirt - dt * 0.5).max(0.0);
        }

        for (&actor, list) in &mut self.decals {
            let is_swimming = swimming.contains(&actor);
            list.retain_mut(|entry| {
                if is_swimming && entry.wash_in_water {
                    entry.opacity -= dt * 0.5;
                    if entry.opacity <= 0.01 {
                        return false;
                    }
                }
                if let Some(ttl) = entry.ttl_remaining_sec.as_mut() {
                    *ttl -= dt;
                    if *ttl <= 0.0 {
                        return false;
                    }
                }
                true
            });
        }
        self.decals.retain(|_, list| !list.is_empty());
    }
}

/// Stored item entry inside a [`StashRegistry`] container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashItem {
    pub item_id: String,
    pub category: String,
    pub quantity: u32,
    pub metadata: String,
}

/// Container registry for confiscating, storing, and returning actor items/weapons/cash.
#[derive(Debug, Clone, Default)]
pub struct StashRegistry {
    containers: BTreeMap<String, Vec<StashItem>>,
}

impl StashRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(
        &mut self,
        container_id: impl Into<String>,
        item_id: impl Into<String>,
        category: impl Into<String>,
        quantity: u32,
        metadata: impl Into<String>,
    ) -> bool {
        let container_id = container_id.into();
        let item_id = item_id.into();
        let category = category.into();
        if container_id.is_empty() || item_id.is_empty() || quantity == 0 {
            return false;
        }
        if !self.containers.contains_key(&container_id)
            && self.containers.len() >= MAX_STASH_CONTAINERS
        {
            return false;
        }
        let items = self.containers.entry(container_id).or_default();
        if let Some(existing) = items
            .iter_mut()
            .find(|i| i.item_id == item_id && i.category == category)
        {
            existing.quantity = existing.quantity.saturating_add(quantity);
            return true;
        }
        if items.len() >= MAX_ITEMS_PER_STASH {
            return false;
        }
        items.push(StashItem {
            item_id,
            category,
            quantity,
            metadata: metadata.into(),
        });
        true
    }

    pub fn take(&mut self, container_id: &str, item_id: &str, quantity: u32) -> u32 {
        if quantity == 0 {
            return 0;
        }
        let Some(items) = self.containers.get_mut(container_id) else {
            return 0;
        };
        let Some(idx) = items.iter().position(|i| i.item_id == item_id) else {
            return 0;
        };
        let taken = items[idx].quantity.min(quantity);
        items[idx].quantity -= taken;
        if items[idx].quantity == 0 {
            items.remove(idx);
        }
        taken
    }

    pub fn list(&self, container_id: &str) -> &[StashItem] {
        self.containers
            .get(container_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn clear(&mut self, container_id: &str) -> Vec<StashItem> {
        self.containers.remove(container_id).unwrap_or_default()
    }
}

/// Spatial trigger volume tracked by [`ZoneRegistry`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggerZone {
    pub id: String,
    pub owner_id: u64,
    pub center_xyz: [f32; 3],
    pub radius_m: f32,
    pub tag: String,
}

/// Actor enter/exit transition detected by [`ZoneRegistry::tick`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneTransition {
    pub zone_id: String,
    pub tag: String,
    pub actor: EntityHandle,
    pub entered: bool,
}

/// Tracks spatial trigger zones and detects actor enter/exit edges.
#[derive(Debug, Clone, Default)]
pub struct ZoneRegistry {
    zones: BTreeMap<String, TriggerZone>,
    occupants: BTreeMap<String, BTreeSet<EntityHandle>>,
}

impl ZoneRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, zone: TriggerZone) -> bool {
        if zone.id.is_empty()
            || !zone.radius_m.is_finite()
            || zone.radius_m <= 0.0
            || !zone.center_xyz.iter().all(|v| v.is_finite())
        {
            return false;
        }
        if !self.zones.contains_key(&zone.id) && self.zones.len() >= MAX_ZONES {
            return false;
        }
        self.zones.insert(zone.id.clone(), zone);
        true
    }

    pub fn unregister(&mut self, id: &str) -> bool {
        self.occupants.remove(id);
        self.zones.remove(id).is_some()
    }

    pub fn clear_owner(&mut self, owner_id: u64) {
        let removed: Vec<String> = self
            .zones
            .iter()
            .filter(|(_, z)| z.owner_id == owner_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in removed {
            self.unregister(&id);
        }
    }

    pub fn tick(&mut self, world: &WorldSnapshot) -> Vec<ZoneTransition> {
        let mut transitions = Vec::new();
        for (id, zone) in &self.zones {
            let r2 = zone.radius_m * zone.radius_m;
            let mut inside = BTreeSet::new();
            for actor in &world.actors {
                let dx = actor.root.position[0] - zone.center_xyz[0];
                let dy = actor.root.position[1] - zone.center_xyz[1];
                let dz = actor.root.position[2] - zone.center_xyz[2];
                if dx * dx + dy * dy + dz * dz <= r2 {
                    inside.insert(actor.handle);
                }
            }
            let prev = self.occupants.entry(id.clone()).or_default();
            for &h in inside.difference(prev) {
                transitions.push(ZoneTransition {
                    zone_id: id.clone(),
                    tag: zone.tag.clone(),
                    actor: h,
                    entered: true,
                });
            }
            for &h in prev.difference(&inside) {
                transitions.push(ZoneTransition {
                    zone_id: id.clone(),
                    tag: zone.tag.clone(),
                    actor: h,
                    entered: false,
                });
            }
            *prev = inside;
        }
        transitions
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::{ActorSnapshot, SkeletonMetrics, TransformPod, WearableFlags};

    #[test]
    fn decal_registry_stacks_decays_and_washes_while_swimming() {
        let mut reg = DecalRegistry::new();
        let actor = EntityHandle::new(3, 1);
        assert!(reg.apply_decal(actor, "mud_splash", "BodyZone.Torso", 0.4, Some(10.0), true));
        assert!(reg.apply_decal(actor, "mud_splash", "BodyZone.Torso", 0.4, Some(10.0), true));
        assert_eq!(reg.get_decals(actor).len(), 1);
        assert_eq!(reg.get_decals(actor)[0].stacks, 2);

        let mut world = WorldSnapshot::with_capacity(1, 0, 0, 0);
        world.actors.push(ActorSnapshot {
            handle: actor,
            actor_seed: 1,
            archetype_hash: 0,
            root: TransformPod::IDENTITY,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            flags: ActorStateFlags::SWIMMING,
            wearables: WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
        });
        reg.tick(3.0, &world);
        assert!(reg.get_decals(actor).is_empty());
        assert!((reg.get_surface_scalars(actor).wetness - 1.0).abs() < 1e-5);
    }

    #[test]
    fn stash_and_zones_operate_deterministically() {
        let mut stash = StashRegistry::new();
        assert!(stash.put("sheriff_locker", "revolver", "weapon", 1, "{}"));
        assert!(stash.put("sheriff_locker", "cash_cents", "currency", 500, ""));
        assert_eq!(stash.list("sheriff_locker").len(), 2);
        assert_eq!(stash.take("sheriff_locker", "cash_cents", 200), 200);
        assert_eq!(stash.list("sheriff_locker")[1].quantity, 300);

        let mut zones = ZoneRegistry::new();
        assert!(zones.register(TriggerZone {
            id: "saloon_door".into(),
            owner_id: 1,
            center_xyz: [10.0, 0.0, 0.0],
            radius_m: 3.0,
            tag: "Zone.Saloon".into(),
        }));
        let actor = EntityHandle::new(1, 1);
        let mut world = WorldSnapshot::with_capacity(1, 0, 0, 0);
        world.actors.push(ActorSnapshot {
            handle: actor,
            actor_seed: 1,
            archetype_hash: 0,
            root: TransformPod {
                position: [11.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            flags: ActorStateFlags::IS_PLAYER,
            wearables: WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
        });
        let enter = zones.tick(&world);
        assert_eq!(enter.len(), 1);
        assert!(enter[0].entered);

        world.actors[0].root.position = [50.0, 0.0, 0.0];
        let exit = zones.tick(&world);
        assert_eq!(exit.len(), 1);
        assert!(!exit[0].entered);
    }
}
