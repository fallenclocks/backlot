use serde::{Deserialize, Serialize};

use crate::{
    calibration::PropGeometry,
    types::{ActorSnapshot, EntityHandle, TickId, WearableFlags},
};

/// Single ground/surface sample beneath a specific anatomical contact point (foot, knee, pelvis).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TerrainContactSample {
    pub point_world: [f32; 3],
    pub ground_z: f32,
    pub normal: [f32; 3],
    pub clearance_m: f32,
    pub hit_entity: Option<EntityHandle>,
    pub material_hash: u32,
    pub valid: bool,
}

impl Default for TerrainContactSample {
    fn default() -> Self {
        Self {
            point_world: [0.0, 0.0, 0.0],
            ground_z: 0.0,
            normal: [0.0, 0.0, 1.0],
            clearance_m: 0.0,
            hit_entity: None,
            material_hash: 0,
            valid: false,
        }
    }
}

/// Multi-point per-limb terrain perception for an active actor (supporting slopes, stairs, kneeling).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ActorTerrainPerception {
    pub actor: EntityHandle,
    pub pelvis: TerrainContactSample,
    pub left_foot: TerrainContactSample,
    pub right_foot: TerrainContactSample,
    pub left_knee: TerrainContactSample,
    pub right_knee: TerrainContactSample,
    pub slope_deg: f32,
    pub avg_normal: [f32; 3],
}

impl Default for ActorTerrainPerception {
    fn default() -> Self {
        Self {
            actor: EntityHandle::INVALID,
            pelvis: TerrainContactSample::default(),
            left_foot: TerrainContactSample::default(),
            right_foot: TerrainContactSample::default(),
            left_knee: TerrainContactSample::default(),
            right_knee: TerrainContactSample::default(),
            slope_deg: 0.0,
            avg_normal: [0.0, 0.0, 1.0],
        }
    }
}

/// Semantic category for a perceived world obstacle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObstacleKind {
    StaticWorld,
    Wall,
    Prop,
    Furniture,
    Vehicle,
    Ped,
    Hazard,
    #[default]
    Unknown,
}

/// Bounding-box or swept-sphere obstacle perceived around the active scene area.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WorldObstacle {
    pub entity: Option<EntityHandle>,
    pub kind: ObstacleKind,
    pub center_world: [f32; 3],
    pub half_extents: [f32; 3],
    pub rotation: [f32; 4],
    pub nearest_dist_m: f32,
    pub normal_toward_actor: [f32; 3],
}

impl Default for WorldObstacle {
    fn default() -> Self {
        Self {
            entity: None,
            kind: ObstacleKind::Unknown,
            center_world: [0.0, 0.0, 0.0],
            half_extents: [0.25, 0.25, 0.5],
            rotation: [0.0, 0.0, 0.0, 1.0],
            nearest_dist_m: 1.0,
            normal_toward_actor: [0.0, -1.0, 0.0],
        }
    }
}

/// Engine-agnostic environmental affordance detected in the actor's surroundings
/// (ledge, bench, chair, wall, counter, vehicle bonnet).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerceivedAffordance {
    pub id: u64,
    pub kind: String,
    pub edge_world: [f32; 3],
    pub normal: [f32; 3],
    pub height_above_ground_m: f32,
    pub free_depth_m: f32,
    pub span_m: f32,
    pub parent_entity: Option<EntityHandle>,
}

/// Live physical proportions & wearable flags observed for an actor.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PerceivedActorDimensions {
    pub actor: EntityHandle,
    pub standing_height_m: f32,
    pub shoulder_height_m: f32,
    pub head_height_m: f32,
    pub upper_leg_m: f32,
    pub lower_leg_m: f32,
    pub arm_len_m: f32,
    pub wearables: WearableFlags,
}

/// Engine-agnostic live world perception snapshot shared across `backlot-bridge`, `backlot-stage`,
/// and native adapters (`RAGE 8`, `RAGE 9`, `MockBridge`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldPerceptionSnapshot {
    pub tick: TickId,
    /// Tick of the spatial scan that produced the cached obstacles. None if unknown.
    /// This dates a scan attempt only. Providers can return misses for unsupported,
    /// failed or budget-limited probes, and the obstacle list can be truncated.
    #[serde(default)]
    pub obstacle_scan_tick: Option<TickId>,
    #[serde(default)]
    pub actor_terrain: Vec<ActorTerrainPerception>,
    #[serde(default)]
    pub obstacles: Vec<WorldObstacle>,
    #[serde(default)]
    pub affordances: Vec<PerceivedAffordance>,
    #[serde(default)]
    pub actor_dimensions: Vec<PerceivedActorDimensions>,
    #[serde(default)]
    pub prop_geometries: Vec<PropGeometry>,
}

impl WorldPerceptionSnapshot {
    pub fn with_capacity(actors: usize, obstacles: usize, affordances: usize) -> Self {
        Self {
            tick: 0,
            obstacle_scan_tick: None,
            actor_terrain: Vec::with_capacity(actors),
            obstacles: Vec::with_capacity(obstacles),
            affordances: Vec::with_capacity(affordances),
            actor_dimensions: Vec::with_capacity(actors),
            prop_geometries: Vec::with_capacity(8),
        }
    }

    pub fn clear_in_place(&mut self) {
        self.tick = 0;
        self.obstacle_scan_tick = None;
        self.actor_terrain.clear();
        self.obstacles.clear();
        self.affordances.clear();
        self.actor_dimensions.clear();
        self.prop_geometries.clear();
    }

    pub fn terrain_for(&self, actor: EntityHandle) -> Option<&ActorTerrainPerception> {
        self.actor_terrain.iter().find(|t| t.actor == actor)
    }

    pub fn dimensions_for(&self, actor: EntityHandle) -> Option<&PerceivedActorDimensions> {
        self.actor_dimensions.iter().find(|d| d.actor == actor)
    }

    pub fn prop_geometry_by_hash(&self, model_hash: u32) -> Option<&PropGeometry> {
        self.prop_geometries
            .iter()
            .find(|g| g.model_hash == model_hash)
    }
}

/// Engine-agnostic interface implemented by native world perception providers (`RAGE 8`, `RAGE 9`, mock).
pub trait WorldPerceptionProvider: Send {
    fn sample_perception(
        &mut self,
        tick: TickId,
        actors: &[ActorSnapshot],
        out: &mut WorldPerceptionSnapshot,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obstacle_scan_tick_is_unknown_for_legacy_or_cleared_snapshots() {
        let legacy: WorldPerceptionSnapshot = serde_json::from_str(r#"{"tick":42}"#).unwrap();
        assert_eq!(legacy.obstacle_scan_tick, None);

        let mut out = WorldPerceptionSnapshot::with_capacity(1, 1, 1);
        assert_eq!(out.obstacle_scan_tick, None);
        out.obstacle_scan_tick = Some(0);
        let encoded = serde_json::to_string(&out).unwrap();
        let decoded: WorldPerceptionSnapshot = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.obstacle_scan_tick, Some(0));
        out.clear_in_place();
        assert_eq!(out.obstacle_scan_tick, None);
    }
}
