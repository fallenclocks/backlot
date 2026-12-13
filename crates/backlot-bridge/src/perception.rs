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

/// Mutually exclusive outcomes for a batch of spatial queries. Providers add one
/// count per request. A fallback may still yield useful best-effort geometry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldProbeCounts {
    pub hits: usize,
    pub misses: usize,
    pub failed: usize,
    pub degraded: usize,
    pub unsupported: usize,
    pub skipped: usize,
    pub unknown: usize,
}

/// Evidence belongs to the original scan, even when its boxes are cached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObstacleScanEvidence {
    #[default]
    Unknown,
    /// Directional sweeps and follow-up top probes cannot establish exhaustive
    /// coverage, even if every query returned a definitive hit or miss.
    Spatial {
        probes: WorldProbeCounts,
        truncated: bool,
    },
    /// An independent provider verified every forbidden box against a known
    /// fixed set, after exclusions. The expected count comes from that set.
    VerifiedFixedBoxes { expected: usize },
}

/// Engine-agnostic live world perception snapshot shared across `backlot-bridge`, `backlot-stage`,
/// and native adapters (`RAGE 8`, `RAGE 9`, `MockBridge`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldPerceptionSnapshot {
    pub tick: TickId,
    /// Tick of the spatial scan that produced the cached obstacles. None if unknown.
    /// This dates the attempt only. See the accompanying evidence for coverage.
    #[serde(default)]
    pub obstacle_scan_tick: Option<TickId>,
    #[serde(default)]
    pub obstacle_scan_evidence: ObstacleScanEvidence,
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
            obstacle_scan_evidence: ObstacleScanEvidence::Unknown,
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
        self.obstacle_scan_evidence = ObstacleScanEvidence::Unknown;
        self.actor_terrain.clear();
        self.obstacles.clear();
        self.affordances.clear();
        self.actor_dimensions.clear();
        self.prop_geometries.clear();
    }

    /// Strict capture requires a same-tick, complete fixed set. The producer
    /// remains responsible for box identities, exclusions and the pose join.
    pub fn strict_obstacles_at(&self, tick: TickId) -> Option<&[WorldObstacle]> {
        let ObstacleScanEvidence::VerifiedFixedBoxes { expected } = self.obstacle_scan_evidence
        else {
            return None;
        };
        if self.tick != tick
            || self.obstacle_scan_tick != Some(tick)
            || !(1..=32).contains(&expected)
            || self.obstacles.len() != expected
        {
            return None;
        }
        for b in &self.obstacles {
            let norm = glam::DQuat::from_array(b.rotation.map(f64::from)).length();
            if matches!(
                b.kind,
                ObstacleKind::Ped | ObstacleKind::Vehicle | ObstacleKind::Unknown
            ) || !b.center_world.iter().all(|v| v.is_finite())
                || !b.half_extents.iter().all(|&v| v.is_finite() && v > 0.0)
                || !norm.is_finite()
                || (norm - 1.0).abs() > 1e-3 + f64::EPSILON
            {
                return None;
            }
        }
        Some(&self.obstacles)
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
        assert_eq!(legacy.obstacle_scan_evidence, ObstacleScanEvidence::Unknown);

        let mut out = WorldPerceptionSnapshot::with_capacity(1, 1, 1);
        assert_eq!(out.obstacle_scan_tick, None);
        out.obstacle_scan_tick = Some(0);
        out.obstacle_scan_evidence = ObstacleScanEvidence::VerifiedFixedBoxes { expected: 1 };
        out.obstacles.push(WorldObstacle {
            kind: ObstacleKind::StaticWorld,
            ..Default::default()
        });
        let encoded = serde_json::to_string(&out).unwrap();
        let decoded: WorldPerceptionSnapshot = serde_json::from_str(&encoded).unwrap();
        assert_eq!(
            decoded.strict_obstacles_at(0),
            Some(out.obstacles.as_slice())
        );
        assert!(decoded.strict_obstacles_at(1).is_none());
        out.tick = 1;
        assert!(out.strict_obstacles_at(0).is_none());
        assert!(out.strict_obstacles_at(1).is_none());
        out.clear_in_place();
        assert_eq!(out.obstacle_scan_tick, None);
        assert_eq!(out.obstacle_scan_evidence, ObstacleScanEvidence::Unknown);
    }

    #[test]
    fn strict_obstacles_require_a_verified_nonempty_intact_fixed_set() {
        let wall = WorldObstacle {
            kind: ObstacleKind::Wall,
            center_world: [1.2, 0.0, 1.0],
            half_extents: [0.1, 2.0, 1.0],
            ..Default::default()
        };
        let mut out = WorldPerceptionSnapshot {
            tick: 5,
            obstacle_scan_tick: Some(5),
            obstacles: vec![wall],
            ..Default::default()
        };
        assert!(out.strict_obstacles_at(5).is_none());
        out.obstacle_scan_evidence = ObstacleScanEvidence::Spatial {
            probes: WorldProbeCounts {
                hits: 1,
                misses: 7,
                ..Default::default()
            },
            truncated: false,
        };
        assert!(out.strict_obstacles_at(5).is_none());
        out.obstacle_scan_evidence = ObstacleScanEvidence::VerifiedFixedBoxes { expected: 2 };
        assert!(out.strict_obstacles_at(5).is_none());
        out.obstacle_scan_evidence = ObstacleScanEvidence::VerifiedFixedBoxes { expected: 1 };
        assert_eq!(out.strict_obstacles_at(5), Some([wall].as_slice()));
        for invalid in [
            WorldObstacle {
                center_world: [f32::NAN; 3],
                ..wall
            },
            WorldObstacle {
                half_extents: [0.0; 3],
                ..wall
            },
            WorldObstacle {
                rotation: [0.0; 4],
                ..wall
            },
            WorldObstacle {
                kind: ObstacleKind::Ped,
                ..wall
            },
        ] {
            out.obstacles[0] = invalid;
            assert!(out.strict_obstacles_at(5).is_none());
        }
        for expected in [0, 33] {
            out.obstacles = vec![wall; expected];
            out.obstacle_scan_evidence = ObstacleScanEvidence::VerifiedFixedBoxes { expected };
            assert!(out.strict_obstacles_at(5).is_none());
        }
    }
}
