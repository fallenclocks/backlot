//! Level 1 Environmental Affordances: Semantic-First (`AnchorModelCatalog`, native RAGE
//! Scenario Points, moving Vehicle bone anchors) with Minimal Geometry Fallback strictly
//! for Flat Walls & Tree Trunks, guarded by all 5 Intent-Safe Anti-Hijack Heuristics.

use std::collections::BTreeMap;

use backlot_bridge::{
    joaat, ActorSnapshot, EntityHandle, PerceivedAffordance, TransformPod, VehicleSnapshot,
    WorldObstacle, WorldPerceptionSnapshot, WorldProbeHit, WorldProbeMask, WorldProbeRequest,
    WorldProbeShape, WorldSnapshot,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    interaction_mesh::{
        fit_surface_primitive_ransac, FittedSurfacePrimitive, SurfaceProbeSample,
    },
    manifest::{ActionWindowKind, PostureState},
};

/// Minimum flat wall / bench span (meters) accepted by Level 1 affordances.
pub const AFFORDANCE_MIN_SPAN_M: f32 = 0.60;
/// Maximum hand speed (m/s) for stable Level 1 engagement.
pub const AFFORDANCE_MAX_HAND_SPEED_MPS: f32 = 0.60;
/// Maximum root yaw angular velocity (deg/s) for stable Level 1 engagement.
pub const AFFORDANCE_MAX_YAW_SPEED_DEG_S: f32 = 120.0;
/// Minimum proximity dwell time (seconds) before engaging a Level 1 affordance.
pub const AFFORDANCE_MIN_DWELL_SEC: f32 = 0.25;
/// Maximum root/limb pull distance (meters) allowed for a Level 1 affordance.
pub const AFFORDANCE_MAX_PULL_M: f32 = 0.18;
/// Maximum torso twist angle (degrees) allowed for a Level 1 affordance.
pub const AFFORDANCE_MAX_TORSO_TWIST_DEG: f32 = 18.0;
/// Maximum normal spread across wall cross-probe hits (degrees).
pub const WALL_MAX_NORMAL_SPREAD_DEG: f32 = 5.0;
/// Maximum vertical normal component (`|n_z| < 0.15`) for vertical walls/trunks.
pub const VERTICAL_SURFACE_MAX_ABS_NZ: f32 = 0.15;
/// Minimum cylindrical trunk diameter accepted as a leanable tree (`>= 0.28 m`).
pub const TREE_MIN_DIAMETER_M: f32 = 0.28;
/// Strict lamppost / thin pole rejection threshold (`< 0.16 m`).
pub const LAMPPOST_MAX_DIAMETER_M: f32 = 0.16;

/// Precedence hierarchy enforcing strict `Level 2 > Level 1 > Level 0` arbitration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactPriorityLevel {
    /// Level 0: automatic foot grounding & terrain/stair adaptation.
    Level0Grounding = 0,
    /// Level 1: semantic-first environmental affordances (seats, walls, vehicle bonnets).
    Level1Affordance = 1,
    /// Level 2: explicit scene-graph pins, effectors, contact anchors, and corridors.
    Level2ExplicitScene = 2,
}

impl ContactPriorityLevel {
    /// Returns `true` if `self` outranks `other` (strict precedence `Level 2 > Level 1 > Level 0`).
    pub const fn overrides(self, other: Self) -> bool {
        (self as u8) > (other as u8)
    }
}

/// Semantic environmental affordance category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AffordanceKind {
    Seat,
    Bed,
    Table,
    BarCounter,
    Bench,
    WallLean,
    TreeLean,
    VehicleBonnet,
    VehicleBoot,
    VehicleSeat,
    VehicleChassis,
}

impl AffordanceKind {
    /// Returns `true` if engaging this affordance morphs a standing actor into a non-standing
    /// posture (requires explicit scene intent when starting from `PostureState::Standing`).
    pub const fn morphs_standing_posture(self) -> bool {
        matches!(
            self,
            Self::Seat | Self::Bed | Self::Bench | Self::WallLean | Self::TreeLean | Self::VehicleSeat
        )
    }
}

/// Resolution tier identifying how a Level 1 affordance was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AffordanceTier {
    /// Tier 1A: Exact model hash entry in [`AnchorModelCatalog`].
    SemanticModelCatalog,
    /// Tier 1A: Native RAGE scenario point.
    NativeScenarioPoint,
    /// Tier 1A: Moving vehicle bone anchor (`bonnet`, `boot`, `seat`, `chassis`).
    VehicleBone,
    /// Tier 1B: 4-ray cross-probe verified flat vertical wall.
    GeometryWall,
    /// Tier 1B: 4-ray cross-probe verified cylindrical tree trunk (`>= 0.28 m`).
    GeometryTree,
}

/// Declarative `[[anchor_models]]` catalog entry mapping a prop/furniture model hash to exact
/// local interaction coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnchorModelEntry {
    #[serde(default)]
    pub model_hash: u64,
    #[serde(default)]
    pub model_name: Option<String>,
    pub kind: AffordanceKind,
    #[serde(default)]
    pub local_offset: [f32; 3],
    #[serde(default)]
    pub local_yaw_deg: f32,
    #[serde(default)]
    pub surface_height_m: f32,
    #[serde(default)]
    pub span_m: f32,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl AnchorModelEntry {
    /// Effective 64-bit model hash (`model_hash` if non-zero, otherwise JOAAT of `model_name`).
    pub fn effective_model_hash(&self) -> u64 {
        if self.model_hash != 0 {
            self.model_hash
        } else if let Some(name) = self.model_name.as_deref() {
            u64::from(joaat(name))
        } else {
            0
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct AnchorModelCatalogFile {
    #[serde(default)]
    anchor_models: Vec<AnchorModelEntry>,
}

/// Tier 1A exact semantic catalog mapping prop/furniture model hashes to local anchor offsets.
#[derive(Debug, Clone, Default)]
pub struct AnchorModelCatalog {
    entries: BTreeMap<u64, Vec<AnchorModelEntry>>,
}

impl AnchorModelCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn parse_toml(input: &str) -> Result<Self, toml::de::Error> {
        let file: AnchorModelCatalogFile = toml::from_str(input)?;
        let mut catalog = Self::new();
        for entry in file.anchor_models {
            catalog.insert(entry);
        }
        Ok(catalog)
    }

    pub fn insert(&mut self, entry: AnchorModelEntry) {
        let hash = entry.effective_model_hash();
        if hash == 0 {
            return;
        }
        self.entries.entry(hash).or_default().push(entry);
    }

    pub fn lookup(&self, model_hash: u64) -> &[AnchorModelEntry] {
        self.entries
            .get(&model_hash)
            .map_or(&[], Vec::as_slice)
    }

    pub fn len(&self) -> usize {
        self.entries.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Live world prop candidate matched against [`AnchorModelCatalog`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldPropCandidate {
    pub entity: EntityHandle,
    pub model_hash: u64,
    pub transform: TransformPod,
}

/// Live native RAGE Scenario Point candidate (Tier 1A).
#[derive(Debug, Clone, PartialEq)]
pub struct ScenarioPointCandidate {
    pub id: u64,
    pub kind: AffordanceKind,
    pub position: [f32; 3],
    pub heading_rad: f32,
    pub occupied: bool,
    pub parent_entity: Option<EntityHandle>,
}

/// Resolved Level 1 environmental affordance in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedAffordance {
    pub tier: AffordanceTier,
    pub kind: AffordanceKind,
    pub world_transform: TransformPod,
    pub surface_normal: [f32; 3],
    pub parent_entity: Option<EntityHandle>,
    pub parent_bone_hash: u32,
    pub candidate_id: u64,
    pub pull_distance_m: f32,
    pub required_torso_twist_deg: f32,
    pub span_m: f32,
}

/// Canonical vehicle anchor bone slots resolved with moving `parent_entity` frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VehicleAnchorBone {
    Bonnet,
    Boot,
    Seat(i8),
    Chassis,
}

impl VehicleAnchorBone {
    pub fn bone_hash(self) -> u32 {
        match self {
            Self::Bonnet => joaat("bonnet"),
            Self::Boot => joaat("boot"),
            Self::Seat(idx) => match idx {
                -1 => joaat("seat_dside_f"),
                0 => joaat("seat_pside_f"),
                1 => joaat("seat_dside_r"),
                2 => joaat("seat_pside_r"),
                _ => joaat("chassis"),
            },
            Self::Chassis => joaat("chassis"),
        }
    }

    pub const fn affordance_kind(self) -> AffordanceKind {
        match self {
            Self::Bonnet => AffordanceKind::VehicleBonnet,
            Self::Boot => AffordanceKind::VehicleBoot,
            Self::Seat(_) => AffordanceKind::VehicleSeat,
            Self::Chassis => AffordanceKind::VehicleChassis,
        }
    }
}

/// Resolve a vehicle bone anchor (`bonnet`, `boot`, `seat`, `chassis`) in world space with
/// moving-frame `parent_entity = Some(vehicle.handle)` and `parent_bone_hash`.
pub fn resolve_vehicle_bone_anchor(
    vehicle: &VehicleSnapshot,
    bone: VehicleAnchorBone,
) -> ResolvedAffordance {
    let ext = Vec3::from_array(vehicle.bounds_half_extents);
    let hx = if ext.x.is_finite() && ext.x > 0.2 { ext.x } else { 0.95 };
    let hy = if ext.y.is_finite() && ext.y > 0.4 { ext.y } else { 2.15 };
    let hz = if ext.z.is_finite() && ext.z > 0.2 { ext.z } else { 0.72 };

    // Canonical z_up_rh: `-Y` forward (bonnet front), `+Y` rear (boot), `+X` left, `-X` right.
    let (local_pos, local_normal, local_yaw) = match bone {
        VehicleAnchorBone::Bonnet => (
            Vec3::new(0.0, -(hy + 0.08), hz * 0.55),
            Vec3::NEG_Y,
            0.0f32,
        ),
        VehicleAnchorBone::Boot => (
            Vec3::new(0.0, hy + 0.08, hz * 0.58),
            Vec3::Y,
            std::f32::consts::PI,
        ),
        VehicleAnchorBone::Seat(idx) => {
            let side = if idx % 2 == 0 { -0.42 * hx } else { 0.42 * hx };
            let row = if idx >= 1 { 0.35 * hy } else { -0.10 * hy };
            (Vec3::new(side, row, hz * 0.25), Vec3::NEG_Y, 0.0)
        }
        VehicleAnchorBone::Chassis => (
            Vec3::new(hx + 0.08, 0.0, hz * 0.45),
            Vec3::X,
            -std::f32::consts::FRAC_PI_2,
        ),
    };

    let v_pos = vehicle.root.position_vec3();
    let v_rot = vehicle.root.rotation_quat();
    let world_pos = v_pos + v_rot * local_pos;
    let world_rot = (v_rot * Quat::from_rotation_z(local_yaw)).normalize();
    let world_normal = (v_rot * local_normal).normalize_or(Vec3::NEG_Y);

    ResolvedAffordance {
        tier: AffordanceTier::VehicleBone,
        kind: bone.affordance_kind(),
        world_transform: TransformPod::from_glam(world_pos, world_rot),
        surface_normal: world_normal.to_array(),
        parent_entity: Some(vehicle.handle),
        parent_bone_hash: bone.bone_hash(),
        candidate_id: (u64::from(vehicle.handle.raw) << 32) | u64::from(bone.bone_hash()),
        pull_distance_m: 0.0,
        required_torso_twist_deg: 0.0,
        span_m: (hx * 2.0).max(AFFORDANCE_MIN_SPAN_M),
    }
}

/// Construct the 4-ray vertical/horizontal cross probe `[upper, lower, left, right]`
/// for Tier 1B Wall & Tree fallback scanning.
///
/// Half-span is `0.32 m` (`0.64 m >= 0.60 m` span) so flat walls verify `>= 0.60 m` span directly
/// while cylindrical tree trunks (`>= 0.28 m`) vs thin lampposts (`< 0.16 m`) are discriminated
/// via flanking normal/depth curvature.
pub fn build_wall_tree_cross_probes(
    actor_pos: Vec3,
    probe_dir_xy: Vec3,
    chest_height_m: f32,
    max_dist_m: f32,
    ignore: &[EntityHandle],
) -> [WorldProbeRequest; 4] {
    let dir = Vec3::new(probe_dir_xy.x, probe_dir_xy.y, 0.0).normalize_or(Vec3::Y);
    let right = Vec3::Z.cross(dir).normalize_or(Vec3::X);
    let dist = if max_dist_m.is_finite() {
        max_dist_m.clamp(0.25, 2.5)
    } else {
        0.90
    };
    let center = Vec3::new(actor_pos.x, actor_pos.y, actor_pos.z + chest_height_m.clamp(0.6, 1.6));
    let half_v = 0.32f32;
    let half_h = 0.32f32;

    let make = |origin: Vec3| WorldProbeRequest {
        start: origin.to_array(),
        end: (origin + dir * dist).to_array(),
        shape: WorldProbeShape::Ray,
        mask: WorldProbeMask::WORLD | WorldProbeMask::OBJECTS,
        ignore: ignore.to_vec(),
    };

    [
        make(center + Vec3::Z * half_v),  // 0: upper
        make(center - Vec3::Z * half_v),  // 1: lower
        make(center - right * half_h),    // 2: left
        make(center + right * half_h),    // 3: right
    ]
}

/// Geometry classification output from Tier 1B 4-ray cross probing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeometryFallbackHit {
    pub tier: AffordanceTier,
    pub kind: AffordanceKind,
    pub center_pos: Vec3,
    pub surface_normal: Vec3,
    pub span_m: f32,
    pub estimated_diameter_m: Option<f32>,
    pub hit_entity: Option<EntityHandle>,
}

fn clean_normal(n: [f32; 3]) -> Option<Vec3> {
    let v = Vec3::from_array(n);
    (v.is_finite() && v.length_squared() > 1e-8).then(|| v.normalize())
}

/// Classify a 4-ray vertical/horizontal cross probe `[upper, lower, left, right]` strictly into:
/// - **Flat Wall**: all 4 hits vertical (`|n_z| < 0.15`), normal spread `< 5°`, coplanar,
///   horizontal & vertical span `>= 0.60 m`.
/// - **Tree Trunk**: vertical spine hits (`upper` & `lower`) vertical with spread `< 5°`,
///   and lateral curvature / flanking geometry consistent with a cylinder of diameter `>= 0.28 m`.
///   **Strictly rejects thin lampposts / poles (`< 0.16 m`) and narrow posts (`< 0.28 m`)!**
pub fn classify_wall_or_tree_cross_probes(
    hits: &[Option<WorldProbeHit>; 4],
    explicit_flank_diameter_m: Option<f32>,
) -> Option<GeometryFallbackHit> {
    let h_up = hits[0]?;
    let h_dn = hits[1]?;

    let n_up = clean_normal(h_up.normal)?;
    let n_dn = clean_normal(h_dn.normal)?;
    if n_up.z.abs() >= VERTICAL_SURFACE_MAX_ABS_NZ || n_dn.z.abs() >= VERTICAL_SURFACE_MAX_ABS_NZ {
        return None;
    }
    let vert_spread_deg = n_up.dot(n_dn).clamp(-1.0, 1.0).acos().to_degrees();
    if vert_spread_deg >= WALL_MAX_NORMAL_SPREAD_DEG {
        return None;
    }

    let p_up = Vec3::from_array(h_up.position);
    let p_dn = Vec3::from_array(h_dn.position);
    let v_span = (p_up.z - p_dn.z).abs();
    if v_span < AFFORDANCE_MIN_SPAN_M {
        return None;
    }
    let avg_vert_n = (n_up + n_dn).normalize_or(n_up);
    let center_v = (p_up + p_dn) * 0.5;

    // Check flanking horizontal probes (`left` & `right`).
    if let (Some(h_l), Some(h_r)) = (hits[2], hits[3]) {
        let n_l = clean_normal(h_l.normal)?;
        let n_r = clean_normal(h_r.normal)?;
        if n_l.z.abs() >= VERTICAL_SURFACE_MAX_ABS_NZ || n_r.z.abs() >= VERTICAL_SURFACE_MAX_ABS_NZ
        {
            return None;
        }
        let p_l = Vec3::from_array(h_l.position);
        let p_r = Vec3::from_array(h_r.position);
        let h_span = Vec3::new(p_r.x - p_l.x, p_r.y - p_l.y, 0.0).length();

        let normals = [n_up, n_dn, n_l, n_r];
        let mut max_spread_deg = 0.0f32;
        for i in 0..4 {
            for j in (i + 1)..4 {
                let ang = normals[i].dot(normals[j]).clamp(-1.0, 1.0).acos().to_degrees();
                max_spread_deg = max_spread_deg.max(ang);
            }
        }

        // Flat wall test: all 4 normals within < 5° and coplanar within 4 cm and span >= 0.60 m.
        let plane_err_l = (p_l - center_v).dot(avg_vert_n).abs();
        let plane_err_r = (p_r - center_v).dot(avg_vert_n).abs();
        if max_spread_deg < WALL_MAX_NORMAL_SPREAD_DEG
            && h_span >= AFFORDANCE_MIN_SPAN_M
            && plane_err_l <= 0.04
            && plane_err_r <= 0.04
        {
            let avg_n = (n_up + n_dn + n_l + n_r).normalize_or(avg_vert_n);
            return Some(GeometryFallbackHit {
                tier: AffordanceTier::GeometryWall,
                kind: AffordanceKind::WallLean,
                center_pos: (p_up + p_dn + p_l + p_r) * 0.25,
                surface_normal: avg_n,
                span_m: h_span.min(v_span),
                estimated_diameter_m: None,
                hit_entity: h_up.hit_entity,
            });
        }

        // Cylindrical tree trunk test from curved flanking normals:
        // First reject 90-deg box corners explicitly via RANSAC normal clustering before applying
        // the 2-point chord heuristic.
        let ransac_samples: Vec<SurfaceProbeSample> = [h_up, h_dn, h_l, h_r]
            .into_iter()
            .map(|h| SurfaceProbeSample {
                position: h.position,
                normal: h.normal,
            })
            .collect();
        if matches!(
            fit_surface_primitive_ransac(&ransac_samples),
            FittedSurfacePrimitive::BoxCorner { .. }
        ) {
            return None;
        }
        // On a cylinder of radius R, two points at chord distance `c` with normal angle `theta`
        // satisfy `2 * R * sin(theta / 2) = c` => `D = c / sin(theta / 2)`.
        let lr_angle_rad = n_l.dot(n_r).clamp(-1.0, 1.0).acos();
        let lr_angle_deg = lr_angle_rad.to_degrees();
        // Require flanking normals to diverge outward (convex cylinder, recessed behind center).
        let recessed_l = (center_v - p_l).dot(avg_vert_n);
        let recessed_r = (center_v - p_r).dot(avg_vert_n);
        if (12.0..=150.0).contains(&lr_angle_deg) && recessed_l > 0.005 && recessed_r > 0.005
        {
            let sin_half = (lr_angle_rad * 0.5).sin();
            if sin_half > 1e-4 {
                let diameter = h_span / sin_half;
                if diameter < LAMPPOST_MAX_DIAMETER_M || diameter < TREE_MIN_DIAMETER_M {
                    return None;
                }
                return Some(GeometryFallbackHit {
                    tier: AffordanceTier::GeometryTree,
                    kind: AffordanceKind::TreeLean,
                    center_pos: center_v,
                    surface_normal: avg_vert_n,
                    span_m: diameter,
                    estimated_diameter_m: Some(diameter),
                    hit_entity: h_up.hit_entity,
                });
            }
        }

        return None;
    }

    // Only center vertical spine hit (wide flanking rays missed around a cylinder):
    // Require explicit tight-probe diameter measurement >= 0.28 m (strictly rejecting < 0.16 m lampposts!).
    if let Some(diam) = explicit_flank_diameter_m.filter(|d| d.is_finite()) {
        if diam < LAMPPOST_MAX_DIAMETER_M || diam < TREE_MIN_DIAMETER_M {
            return None;
        }
        return Some(GeometryFallbackHit {
            tier: AffordanceTier::GeometryTree,
            kind: AffordanceKind::TreeLean,
            center_pos: center_v,
            surface_normal: avg_vert_n,
            span_m: diam,
            estimated_diameter_m: Some(diam),
            hit_entity: h_up.hit_entity,
        });
    }

    None
}

/// Geometry-first RANSAC surface classifier accepting an arbitrary cluster of 3D [`WorldProbeHit`]s.
///
/// Supports thin cylindrical props down to `3 cm` diameter (`4 cm` pipes) up to `3 m` trees, flat walls,
/// and explicitly rejects `90°` box corners so rectangular pillars never masquerade as `TreeLean`.
pub fn classify_surface_probes_ransac(hits: &[WorldProbeHit]) -> Option<GeometryFallbackHit> {
    if hits.len() < 4 {
        return None;
    }
    let samples: Vec<SurfaceProbeSample> = hits
        .iter()
        .map(|h| SurfaceProbeSample {
            position: h.position,
            normal: h.normal,
        })
        .collect();
    let entity = hits.iter().find_map(|h| h.hit_entity);
    match fit_surface_primitive_ransac(&samples) {
        FittedSurfacePrimitive::Plane {
            origin,
            normal,
            ..
        } => {
            let n = clean_normal(normal)?;
            if n.z.abs() >= VERTICAL_SURFACE_MAX_ABS_NZ {
                return None;
            }
            Some(GeometryFallbackHit {
                tier: AffordanceTier::GeometryWall,
                kind: AffordanceKind::WallLean,
                center_pos: Vec3::from_array(origin),
                surface_normal: n,
                span_m: AFFORDANCE_MIN_SPAN_M,
                estimated_diameter_m: None,
                hit_entity: entity,
            })
        }
        FittedSurfacePrimitive::Cylinder {
            axis_origin,
            radius_m,
            ..
        } => {
            let diam = radius_m * 2.0;
            if diam < 0.03 {
                return None;
            }
            let c = Vec3::from_array(axis_origin);
            let centroid = hits
                .iter()
                .map(|h| Vec3::from_array(h.position))
                .fold(Vec3::ZERO, |a, b| a + b)
                / (hits.len() as f32);
            let radial_n = Vec3::new(centroid.x - c.x, centroid.y - c.y, 0.0)
                .try_normalize()
                .unwrap_or(Vec3::Y);
            Some(GeometryFallbackHit {
                tier: AffordanceTier::GeometryTree,
                kind: AffordanceKind::TreeLean,
                center_pos: c + radial_n * radius_m,
                surface_normal: radial_n,
                span_m: diam,
                estimated_diameter_m: Some(diam),
                hit_entity: entity,
            })
        }
        FittedSurfacePrimitive::BoxCorner { .. } | FittedSurfacePrimitive::None => None,
    }
}

/// Evaluation context enforcing all 5 Intent-Safe Anti-Hijack Heuristics for Level 1 affordances.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AffordanceScanContext {
    pub current_posture: PostureState,
    /// Heuristic #1: `false` prevents morphing `Standing` posture without explicit scene intent.
    pub scene_intent_allows_standing_morph: bool,
    /// Heuristic #2: current peak hand speed in m/s (must be `< 0.60 m/s`).
    pub hand_speed_mps: f32,
    /// Heuristic #2: current root yaw angular speed in deg/s (must be `< 120 deg/s`).
    pub root_yaw_speed_deg_s: f32,
    /// Heuristic #4: `true` during `ActionWindowKind::Hit | ActionWindowKind::Parry`.
    pub combat_window_active: bool,
    /// Heuristic #5: active priority level on this actor (Level 2 suppresses Level 1!).
    pub active_priority: ContactPriorityLevel,
    pub dt: f32,
}

impl Default for AffordanceScanContext {
    fn default() -> Self {
        Self {
            current_posture: PostureState::Standing,
            scene_intent_allows_standing_morph: false,
            hand_speed_mps: 0.0,
            root_yaw_speed_deg_s: 0.0,
            combat_window_active: false,
            active_priority: ContactPriorityLevel::Level0Grounding,
            dt: 1.0 / 60.0,
        }
    }
}

impl AffordanceScanContext {
    pub fn from_action_windows(mut self, windows: &[ActionWindowKind]) -> Self {
        self.combat_window_active = windows
            .iter()
            .any(|w| matches!(w, ActionWindowKind::Hit | ActionWindowKind::Parry));
        self
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct DwellTracker {
    candidate_id: u64,
    dwell_sec: f32,
}

/// Semantic-First, Geometry-Fallback Level 1 Affordance Scanner with per-actor anti-hijack
/// dwell tracking and strict `Level 2 > Level 1 > Level 0` precedence.
#[derive(Debug, Default, Clone)]
pub struct AffordanceScanner {
    dwell: BTreeMap<EntityHandle, DwellTracker>,
}

impl AffordanceScanner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset_actor(&mut self, actor: EntityHandle) {
        self.dwell.remove(&actor);
    }

    pub fn clear(&mut self) {
        self.dwell.clear();
    }

    /// Scan for the highest-priority valid Level 1 affordance for `actor`, checking:
    /// 1. Tier 1A: `AnchorModelCatalog` props, native RAGE Scenario Points, and moving Vehicles.
    /// 2. Tier 1B: 4-ray cross-probe Wall / Tree fallback (only when no Tier 1A anchor matches).
    ///
    /// Enforces all 5 Intent-Safe Anti-Hijack Heuristics before returning `Some(ResolvedAffordance)`.
    #[allow(clippy::too_many_arguments)]
    pub fn scan(
        &mut self,
        actor: &ActorSnapshot,
        world: &WorldSnapshot,
        catalog: &AnchorModelCatalog,
        props: &[WorldPropCandidate],
        scenarios: &[ScenarioPointCandidate],
        cross_probes: Option<&[Option<WorldProbeHit>; 4]>,
        tree_diameter_hint_m: Option<f32>,
        ctx: AffordanceScanContext,
    ) -> Option<ResolvedAffordance> {
        // Heuristic #5: strict precedence `Level 2 > Level 1 > Level 0`.
        if ctx.active_priority.overrides(ContactPriorityLevel::Level1Affordance) {
            self.dwell.remove(&actor.handle);
            return None;
        }
        // Heuristic #4: suppress during Hit or Parry action windows.
        if ctx.combat_window_active {
            self.dwell.remove(&actor.handle);
            return None;
        }
        // Heuristic #2: motion stability gates (`hand_speed < 0.60 m/s`, `yaw_speed < 120 deg/s`).
        if !ctx.hand_speed_mps.is_finite()
            || ctx.hand_speed_mps >= AFFORDANCE_MAX_HAND_SPEED_MPS
            || !ctx.root_yaw_speed_deg_s.is_finite()
            || ctx.root_yaw_speed_deg_s.abs() >= AFFORDANCE_MAX_YAW_SPEED_DEG_S
        {
            self.dwell.remove(&actor.handle);
            return None;
        }

        let actor_pos = actor.root.position_vec3();
        let actor_rot = actor.root.rotation_quat();
        let actor_fwd = (actor_rot * Vec3::NEG_Y).normalize_or(Vec3::NEG_Y);

        let evaluate_fit = |mut cand: ResolvedAffordance| -> Option<ResolvedAffordance> {
            // Heuristic #1: never morph `Standing` without explicit scene intent.
            if ctx.current_posture == PostureState::Standing
                && !ctx.scene_intent_allows_standing_morph
                && cand.kind.morphs_standing_posture()
            {
                return None;
            }
            // Heuristic #2: flat walls/benches/counters require span >= 0.60 m.
            if matches!(
                cand.kind,
                AffordanceKind::WallLean | AffordanceKind::Bench | AffordanceKind::BarCounter
            ) && cand.span_m < AFFORDANCE_MIN_SPAN_M
            {
                return None;
            }
            // Heuristic #3: cap pull <= 0.18 m and torso twist <= 18 deg.
            let c_pos = cand.world_transform.position_vec3();
            let pull = Vec3::new(c_pos.x - actor_pos.x, c_pos.y - actor_pos.y, 0.0).length();
            if !pull.is_finite() || pull > AFFORDANCE_MAX_PULL_M {
                return None;
            }
            let cand_fwd = (cand.world_transform.rotation_quat() * Vec3::NEG_Y)
                .normalize_or(actor_fwd);
            let twist_deg = Vec3::new(actor_fwd.x, actor_fwd.y, 0.0)
                .normalize_or(Vec3::NEG_Y)
                .dot(Vec3::new(cand_fwd.x, cand_fwd.y, 0.0).normalize_or(Vec3::NEG_Y))
                .clamp(-1.0, 1.0)
                .acos()
                .to_degrees();
            if !twist_deg.is_finite() || twist_deg > AFFORDANCE_MAX_TORSO_TWIST_DEG {
                return None;
            }
            cand.pull_distance_m = pull;
            cand.required_torso_twist_deg = twist_deg;
            Some(cand)
        };

        let mut best: Option<ResolvedAffordance> = None;
        let consider = |best: &mut Option<ResolvedAffordance>, cand: ResolvedAffordance| {
            if let Some(fitted) = evaluate_fit(cand) {
                let replace = match *best {
                    None => true,
                    Some(prev) => {
                        (fitted.tier as u8) < (prev.tier as u8)
                            || (fitted.tier == prev.tier
                                && fitted.pull_distance_m < prev.pull_distance_m)
                    }
                };
                if replace {
                    *best = Some(fitted);
                }
            }
        };

        // --- Tier 1A.1: AnchorModelCatalog exact prop/furniture anchors ---
        for prop in props {
            let entries = catalog.lookup(prop.model_hash);
            if entries.is_empty() {
                continue;
            }
            let p_pos = prop.transform.position_vec3();
            let p_rot = prop.transform.rotation_quat();
            for (idx, entry) in entries.iter().enumerate() {
                let w_pos = p_pos + p_rot * Vec3::from_array(entry.local_offset);
                let w_rot = (p_rot * Quat::from_rotation_z(entry.local_yaw_deg.to_radians()))
                    .normalize();
                let w_norm = (w_rot * Vec3::NEG_Y).normalize_or(Vec3::NEG_Y);
                let cid = prop.model_hash ^ ((u64::from(prop.entity.raw) << 16) + idx as u64);
                consider(
                    &mut best,
                    ResolvedAffordance {
                        tier: AffordanceTier::SemanticModelCatalog,
                        kind: entry.kind,
                        world_transform: TransformPod::from_glam(w_pos, w_rot),
                        surface_normal: w_norm.to_array(),
                        parent_entity: Some(prop.entity),
                        parent_bone_hash: 0,
                        candidate_id: cid,
                        pull_distance_m: 0.0,
                        required_torso_twist_deg: 0.0,
                        span_m: if entry.span_m > 0.0 {
                            entry.span_m
                        } else {
                            AFFORDANCE_MIN_SPAN_M
                        },
                    },
                );
            }
        }

        // --- Tier 1A.2: Native RAGE Scenario Points ---
        for sp in scenarios {
            if sp.occupied {
                continue;
            }
            let rot = Quat::from_rotation_z(sp.heading_rad);
            let norm = (rot * Vec3::NEG_Y).normalize_or(Vec3::NEG_Y);
            consider(
                &mut best,
                ResolvedAffordance {
                    tier: AffordanceTier::NativeScenarioPoint,
                    kind: sp.kind,
                    world_transform: TransformPod::from_glam(Vec3::from_array(sp.position), rot),
                    surface_normal: norm.to_array(),
                    parent_entity: sp.parent_entity,
                    parent_bone_hash: 0,
                    candidate_id: sp.id,
                    pull_distance_m: 0.0,
                    required_torso_twist_deg: 0.0,
                    span_m: AFFORDANCE_MIN_SPAN_M,
                },
            );
        }

        // --- Tier 1A.3: Moving Vehicle Bone Anchors (bonnet, boot, seat, chassis) ---
        for veh in &world.vehicles {
            for bone in [
                VehicleAnchorBone::Bonnet,
                VehicleAnchorBone::Boot,
                VehicleAnchorBone::Chassis,
                VehicleAnchorBone::Seat(-1),
                VehicleAnchorBone::Seat(0),
            ] {
                consider(&mut best, resolve_vehicle_bone_anchor(veh, bone));
            }
        }

        // --- Tier 1B: Minimal Geometry Fallback strictly for Walls & Trees (only if Tier 1A missed) ---
        if best.is_none() {
            if let Some(hits) = cross_probes {
                if let Some(geo) = classify_wall_or_tree_cross_probes(hits, tree_diameter_hint_m) {
                    // Wall/Tree lean faces outward along surface normal (`-Y` forward aligned to `surface_normal`).
                    let yaw = geo.surface_normal.x.atan2(-geo.surface_normal.y);
                    let rot = Quat::from_rotation_z(yaw);
                    let cid = 0x7A11_0000u64
                        ^ ((geo.center_pos.x * 100.0) as i32 as u64).wrapping_mul(31)
                        ^ ((geo.center_pos.y * 100.0) as i32 as u64).wrapping_mul(131);
                    consider(
                        &mut best,
                        ResolvedAffordance {
                            tier: geo.tier,
                            kind: geo.kind,
                            world_transform: TransformPod::from_glam(geo.center_pos, rot),
                            surface_normal: geo.surface_normal.to_array(),
                            parent_entity: geo.hit_entity,
                            parent_bone_hash: 0,
                            candidate_id: cid,
                            pull_distance_m: 0.0,
                            required_torso_twist_deg: 0.0,
                            span_m: geo.span_m,
                        },
                    );
                }
            }
        }

        let Some(winner) = best else {
            self.dwell.remove(&actor.handle);
            return None;
        };

        // Heuristic #2: require dwell >= 0.25 s on the same affordance candidate before locking on.
        let safe_dt = if ctx.dt.is_finite() && ctx.dt > 0.0 {
            ctx.dt
        } else {
            0.0
        };
        let entry = self.dwell.entry(actor.handle).or_default();
        if entry.candidate_id == winner.candidate_id {
            entry.dwell_sec += safe_dt;
        } else {
            entry.candidate_id = winner.candidate_id;
            entry.dwell_sec = safe_dt;
        }
        if entry.dwell_sec + 1e-5 >= AFFORDANCE_MIN_DWELL_SEC {
            Some(winner)
        } else {
            None
        }
    }
}

/// Maximum horizontal search radius (meters) for world-perception affordance auto-staging.
pub const PERCEIVED_AFFORDANCE_MAX_SEARCH_M: f32 = 4.0;
/// Minimum horizontal clearance (meters) from unrelated obstacles for staged scene origins.
pub const PERCEIVED_AFFORDANCE_MIN_CLEARANCE_M: f32 = 0.32;
/// Minimum free depth (meters) in front of a perceived affordance edge for safe actor staging.
pub const PERCEIVED_AFFORDANCE_MIN_FREE_DEPTH_M: f32 = 0.35;

/// Resolved world-perception staging snap produced by [`resolve_perceived_affordance_staging`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerceivedAffordanceSnap {
    /// Stable identifier of the matched [`PerceivedAffordance`].
    pub affordance_id: u64,
    /// Canonical requested anchor tag matched from the manifest (e.g. `"wall"`, `"bench"`, `"vehicle"`).
    pub matched_anchor: String,
    /// Semantic affordance category derived from the perceived affordance kind.
    pub kind: AffordanceKind,
    /// Snapped scene origin in world space (`z_up_rh`), stood off cleanly from the affordance edge
    /// and clear of nearby obstacles.
    pub snapped_origin: [f32; 3],
    /// Snapped scene heading yaw in radians (canonical `-Y` forward aligned to `surface_normal`).
    pub snapped_yaw_rad: f32,
    /// Unit outward surface normal of the matched affordance in world space.
    pub surface_normal: [f32; 3],
    /// Perceived height of the affordance surface above local ground in meters.
    pub surface_height_m: f32,
    /// Horizontal distance moved from `scene_origin` to `snapped_origin` in meters.
    pub snap_distance_m: f32,
    /// Minimum horizontal clearance from non-parent perceived obstacles in meters (`10.0` if none).
    pub obstacle_clearance_m: f32,
    /// Owning entity handle if the affordance belongs to a prop, furniture, or vehicle.
    pub parent_entity: Option<EntityHandle>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorTokenClass {
    Wall,
    Bench,
    Seat,
    Chair,
    Counter,
    Table,
    Ledge,
    Bed,
    Vehicle,
}

impl AnchorTokenClass {
    fn from_token(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "wall" | "wall_lean" | "flat_wall" | "pillar" | "column" => Some(Self::Wall),
            "bench" | "park_bench" => Some(Self::Bench),
            "seat" | "vehicle_seat" => Some(Self::Seat),
            "chair" | "stool" | "couch" | "sofa" => Some(Self::Chair),
            "counter" | "bar" | "bar_counter" => Some(Self::Counter),
            "table" | "desk" => Some(Self::Table),
            "ledge" | "wall_ledge" | "rail" | "railing" | "balcony" => Some(Self::Ledge),
            "bed" | "mattress" | "cot" => Some(Self::Bed),
            "vehicle" | "car" | "bonnet" | "hood" | "boot" | "trunk" | "vehicle_bonnet"
            | "vehicle_boot" | "vehicle_chassis" => Some(Self::Vehicle),
            _ => None,
        }
    }

    fn affordance_kind_for_raw(self, raw_perceived: &str) -> AffordanceKind {
        let lower = raw_perceived.trim().to_ascii_lowercase();
        match self {
            Self::Wall => AffordanceKind::WallLean,
            Self::Bench => AffordanceKind::Bench,
            Self::Seat | Self::Chair => {
                if lower.contains("vehicle") {
                    AffordanceKind::VehicleSeat
                } else {
                    AffordanceKind::Seat
                }
            }
            Self::Counter => AffordanceKind::BarCounter,
            Self::Table => AffordanceKind::Table,
            Self::Ledge => AffordanceKind::BarCounter,
            Self::Bed => AffordanceKind::Bed,
            Self::Vehicle => {
                if lower.contains("boot") || lower.contains("trunk") {
                    AffordanceKind::VehicleBoot
                } else if lower.contains("seat") {
                    AffordanceKind::VehicleSeat
                } else if lower.contains("chassis") {
                    AffordanceKind::VehicleChassis
                } else {
                    AffordanceKind::VehicleBonnet
                }
            }
        }
    }

    const fn standoff_m(self) -> f32 {
        match self {
            Self::Wall => 0.38,
            Self::Bench | Self::Seat | Self::Chair => 0.32,
            Self::Counter | Self::Table | Self::Ledge => 0.42,
            Self::Bed => 0.36,
            Self::Vehicle => 0.44,
        }
    }

    const fn min_span_m(self) -> f32 {
        match self {
            Self::Chair | Self::Seat => 0.40,
            _ => AFFORDANCE_MIN_SPAN_M,
        }
    }
}

/// Evaluate semantic compatibility between a manifest `requested` anchor token and a perceived
/// affordance `kind` string. Returns `Some((canonical_matched_class, exact_match_bonus))`.
fn match_anchor_to_perceived(
    requested_raw: &str,
    perceived_raw: &str,
) -> Option<(AnchorTokenClass, f32)> {
    let req_norm = requested_raw.trim().to_ascii_lowercase();
    let per_norm = perceived_raw.trim().to_ascii_lowercase();
    let req_cls = AnchorTokenClass::from_token(&req_norm)?;
    let per_cls = AnchorTokenClass::from_token(&per_norm)?;

    if req_norm == per_norm || req_cls == per_cls {
        let exact_bonus = if req_norm == per_norm { 0.30 } else { 0.22 };
        return Some((per_cls, exact_bonus));
    }

    // Controlled semantic cross-matching within compatible furniture/surface families.
    let compatible = matches!(
        (req_cls, per_cls),
        (AnchorTokenClass::Seat, AnchorTokenClass::Chair | AnchorTokenClass::Bench)
            | (AnchorTokenClass::Chair, AnchorTokenClass::Seat)
            | (AnchorTokenClass::Bench, AnchorTokenClass::Seat | AnchorTokenClass::Ledge)
            | (AnchorTokenClass::Counter, AnchorTokenClass::Table | AnchorTokenClass::Ledge)
            | (AnchorTokenClass::Table, AnchorTokenClass::Counter)
            | (AnchorTokenClass::Ledge, AnchorTokenClass::Counter | AnchorTokenClass::Bench)
            | (AnchorTokenClass::Vehicle, AnchorTokenClass::Seat)
                if !(req_cls == AnchorTokenClass::Vehicle
                    && per_cls == AnchorTokenClass::Seat
                    && !per_norm.contains("vehicle"))
    );
    compatible.then_some((per_cls, 0.08))
}

fn shortest_yaw_diff_rad(a: f32, b: f32) -> f32 {
    let mut d = (a - b) % std::f32::consts::TAU;
    if d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    } else if d < -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    d.abs()
}

fn horizontal_obb_signed_distance(
    p_xy: Vec3,
    z_lo: f32,
    z_hi: f32,
    obs: &WorldObstacle,
) -> Option<f32> {
    let center = Vec3::from_array(obs.center_world);
    let half = Vec3::from_array(obs.half_extents);
    if !center.is_finite()
        || !half.is_finite()
        || half.x <= 1e-4
        || half.y <= 1e-4
        || half.z <= 1e-4
    {
        return None;
    }
    let raw_q = Quat::from_xyzw(
        obs.rotation[0],
        obs.rotation[1],
        obs.rotation[2],
        obs.rotation[3],
    );
    let rot = if raw_q.is_finite() && raw_q.length_squared() > 1e-8 {
        raw_q.normalize()
    } else {
        Quat::IDENTITY
    };
    let world_half_z = (rot * Vec3::X).z.abs() * half.x
        + (rot * Vec3::Y).z.abs() * half.y
        + (rot * Vec3::Z).z.abs() * half.z;
    if center.z + world_half_z < z_lo || center.z - world_half_z > z_hi {
        return None;
    }
    let sample_z = center.z.clamp(z_lo, z_hi);
    let local = rot.inverse() * (Vec3::new(p_xy.x, p_xy.y, sample_z) - center);
    let dx = local.x.abs() - half.x;
    let dy = local.y.abs() - half.y;
    let dist = if dx > 0.0 || dy > 0.0 {
        dx.max(0.0).hypot(dy.max(0.0))
    } else {
        dx.max(dy)
    };
    dist.is_finite().then_some(dist)
}

fn min_obstacle_clearance_at(
    pos: Vec3,
    aff: &PerceivedAffordance,
    obstacles: &[WorldObstacle],
) -> f32 {
    let z_lo = pos.z + 0.05;
    let z_hi = pos.z + 1.85;
    let mut min_clear = 10.0_f32;
    for obs in obstacles {
        // Ignore the matched affordance's own owning entity bounding box so staging cleanly
        // in front of a chair, bench, counter, or vehicle isn't falsely rejected by its own OBB.
        if let (Some(oe), Some(pe)) = (obs.entity, aff.parent_entity) {
            if oe == pe {
                continue;
            }
        }
        if let Some(d) = horizontal_obb_signed_distance(pos, z_lo, z_hi, obs) {
            min_clear = min_clear.min(d);
        }
    }
    min_clear
}

/// Match manifest `anchors` (`wall`, `bench`, `seat`, `chair`, `counter`, `table`, `ledge`, `bed`,
/// `vehicle`) smoothly against live [`WorldPerceptionSnapshot::affordances`] while respecting
/// obstacle clearance from [`WorldPerceptionSnapshot::obstacles`].
///
/// Slides smoothly along wide affordance spans (walls, benches, counters) to pick the closest
/// obstacle-free staging origin, aligns canonical `-Y` forward cleanly to the affordance outward
/// normal, and returns `None` when no unobstructed matching affordance is within range.
pub fn resolve_perceived_affordance_staging(
    requested_anchors: &[String],
    scene_origin: [f32; 3],
    scene_yaw_rad: f32,
    perception: &WorldPerceptionSnapshot,
) -> Option<PerceivedAffordanceSnap> {
    if requested_anchors.is_empty() || perception.affordances.is_empty() {
        return None;
    }
    let origin = Vec3::from_array(scene_origin);
    if !origin.is_finite() {
        return None;
    }
    let safe_yaw = if scene_yaw_rad.is_finite() {
        scene_yaw_rad
    } else {
        0.0
    };

    let mut best: Option<(f32, PerceivedAffordanceSnap)> = None;

    for aff in &perception.affordances {
        let edge = Vec3::from_array(aff.edge_world);
        if !edge.is_finite() {
            continue;
        }
        let Some(n_raw) = clean_normal(aff.normal) else {
            continue;
        };
        let n_xy_raw = Vec3::new(n_raw.x, n_raw.y, 0.0);
        if n_xy_raw.length_squared() <= 1e-6 {
            continue;
        }
        let n_xy = n_xy_raw.normalize();

        // Find highest-affinity matching anchor tag from `requested_anchors`.
        let mut best_match: Option<(&str, AnchorTokenClass, f32)> = None;
        for req in requested_anchors {
            if let Some((cls, bonus)) = match_anchor_to_perceived(req, &aff.kind) {
                if best_match.is_none_or(|(_, _, prev_b)| bonus > prev_b) {
                    best_match = Some((req.as_str(), cls, bonus));
                }
            }
        }
        let Some((matched_req, cls, match_bonus)) = best_match else {
            continue;
        };

        let span_m = if aff.span_m.is_finite() {
            aff.span_m
        } else {
            0.0
        };
        if span_m < cls.min_span_m() {
            continue;
        }
        let free_depth_m = if aff.free_depth_m.is_finite() {
            aff.free_depth_m
        } else {
            0.0
        };
        if free_depth_m < PERCEIVED_AFFORDANCE_MIN_FREE_DEPTH_M {
            continue;
        }

        let surf_h = if aff.height_above_ground_m.is_finite() {
            aff.height_above_ground_m.clamp(0.0, 2.5)
        } else {
            0.0
        };
        let ground_z = edge.z - surf_h;
        if (ground_z - origin.z).abs() > 1.60 {
            continue;
        }

        let standoff = cls.standoff_m().min((free_depth_m * 0.85).max(0.24));
        let tangent = Vec3::Z.cross(n_xy).normalize_or(Vec3::X);
        let half_usable = ((span_m * 0.5) - 0.28).max(0.0);

        // Project `scene_origin` laterally onto the usable span so snapping to a long wall/bench
        // slides minimally along the edge, then try smooth lateral shifts if blocked by obstacles.
        let s_proj = (origin - edge).dot(tangent).clamp(-half_usable, half_usable);
        let mut lateral_samples: Vec<f32> = Vec::with_capacity(13);
        lateral_samples.push(s_proj);
        if half_usable > 0.05 {
            for delta in [0.22_f32, -0.22, 0.45, -0.45, 0.75, -0.75, 1.10, -1.10] {
                let s = (s_proj + delta).clamp(-half_usable, half_usable);
                if !lateral_samples.iter().any(|&prev| (prev - s).abs() < 0.02) {
                    lateral_samples.push(s);
                }
            }
            for endpoint in [0.0_f32, -half_usable, half_usable] {
                if !lateral_samples
                    .iter()
                    .any(|&prev| (prev - endpoint).abs() < 0.02)
                {
                    lateral_samples.push(endpoint);
                }
            }
        }

        let snapped_yaw_rad = n_xy.x.atan2(-n_xy.y);
        let yaw_diff = shortest_yaw_diff_rad(snapped_yaw_rad, safe_yaw);

        let mut best_site: Option<(f32, Vec3, f32, f32)> = None;
        for s in lateral_samples {
            let cand_xy = edge + tangent * s + n_xy * standoff;
            let cand_pos = Vec3::new(cand_xy.x, cand_xy.y, ground_z);
            let snap_dist = Vec3::new(cand_pos.x - origin.x, cand_pos.y - origin.y, 0.0).length();
            if !snap_dist.is_finite() || snap_dist > PERCEIVED_AFFORDANCE_MAX_SEARCH_M {
                continue;
            }
            let clearance = min_obstacle_clearance_at(cand_pos, aff, &perception.obstacles);
            if clearance < PERCEIVED_AFFORDANCE_MIN_CLEARANCE_M {
                continue;
            }
            // Prefer minimal snap distance, with gentle bonus for generous obstacle clearance.
            let site_cost = snap_dist - clearance.min(1.0) * 0.06;
            if best_site.is_none_or(|(prev_c, _, _, _)| site_cost < prev_c) {
                best_site = Some((site_cost, cand_pos, snap_dist, clearance));
            }
        }

        let Some((_, snapped_pos, snap_distance_m, obstacle_clearance_m)) = best_site else {
            continue;
        };

        let total_score =
            snap_distance_m + 0.35 * yaw_diff - match_bonus - obstacle_clearance_m.min(1.0) * 0.06;
        let cand_snap = PerceivedAffordanceSnap {
            affordance_id: aff.id,
            matched_anchor: matched_req.trim().to_ascii_lowercase(),
            kind: cls.affordance_kind_for_raw(&aff.kind),
            snapped_origin: snapped_pos.to_array(),
            snapped_yaw_rad,
            surface_normal: n_xy.to_array(),
            surface_height_m: surf_h,
            snap_distance_m,
            obstacle_clearance_m,
            parent_entity: aff.parent_entity,
        };

        let replace = match &best {
            None => true,
            Some((prev_score, prev_snap)) => {
                total_score < *prev_score - 1e-5
                    || ((total_score - *prev_score).abs() <= 1e-5
                        && cand_snap.affordance_id < prev_snap.affordance_id)
            }
        };
        if replace {
            best = Some((total_score, cand_snap));
        }
    }

    best.map(|(_, snap)| snap)
}

#[cfg(test)]
mod tests {
    use backlot_bridge::{
        ActorStateFlags, AnatomyIdentityKey, ProbeEntityKind, SkeletonMetrics, WearableFlags,
    };

    use super::*;

    fn make_actor(pos: Vec3, yaw_rad: f32) -> ActorSnapshot {
        ActorSnapshot {
            handle: EntityHandle::new(10, 1),
            actor_seed: 1,
            archetype_hash: 0x1000,
            root: TransformPod::from_glam(pos, Quat::from_rotation_z(yaw_rad)),
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags: ActorStateFlags::empty(),
            wearables: WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: AnatomyIdentityKey::default(),
        }
    }

    #[test]
    fn semantic_catalog_and_vehicle_bonnet_outrank_geometry_and_enforce_all_5_anti_hijack_rules() {
        let catalog = AnchorModelCatalog::parse_toml(
            r#"
[[anchor_models]]
model_name = "prop_chair_01a"
kind = "seat"
local_offset = [0.0, -0.05, 0.45]
local_yaw_deg = 0.0
surface_height_m = 0.45
span_m = 0.65
"#,
        )
        .expect("parse catalog");
        assert_eq!(catalog.len(), 1);

        let chair_hash = u64::from(joaat("prop_chair_01a"));
        let prop = WorldPropCandidate {
            entity: EntityHandle::new(80, 1),
            model_hash: chair_hash,
            transform: TransformPod::from_glam(Vec3::new(0.0, 0.10, 0.0), Quat::IDENTITY),
        };
        let actor = make_actor(Vec3::new(0.0, 0.0, 0.0), 0.0);
        let world = WorldSnapshot::default();
        let mut scanner = AffordanceScanner::new();

        // Rule #1: Standing WITHOUT scene intent MUST NOT morph into Seat!
        let no_intent = AffordanceScanContext {
            current_posture: PostureState::Standing,
            scene_intent_allows_standing_morph: false,
            dt: 0.30,
            ..Default::default()
        };
        assert!(scanner
            .scan(&actor, &world, &catalog, &[prop], &[], None, None, no_intent)
            .is_none());

        // Rule #2: Dwell < 0.25 s does not trigger yet; >= 0.25 s engages cleanly!
        let with_intent = AffordanceScanContext {
            current_posture: PostureState::Standing,
            scene_intent_allows_standing_morph: true,
            dt: 0.10,
            ..Default::default()
        };
        assert!(scanner
            .scan(&actor, &world, &catalog, &[prop], &[], None, None, with_intent)
            .is_none());
        assert!(scanner
            .scan(&actor, &world, &catalog, &[prop], &[], None, None, with_intent)
            .is_none());
        let hit = scanner
            .scan(&actor, &world, &catalog, &[prop], &[], None, None, with_intent)
            .expect("must engage after >= 0.25s dwell");
        assert_eq!(hit.tier, AffordanceTier::SemanticModelCatalog);
        assert_eq!(hit.kind, AffordanceKind::Seat);
        assert_eq!(hit.parent_entity, Some(prop.entity));

        // Rule #2b: fast hand speed (>= 0.60 m/s) or fast yaw (>= 120 deg/s) suppresses!
        let fast_hand = AffordanceScanContext {
            hand_speed_mps: 0.75,
            ..with_intent
        };
        assert!(scanner
            .scan(&actor, &world, &catalog, &[prop], &[], None, None, fast_hand)
            .is_none());

        // Rule #3: pull > 0.18 m OR torso twist > 18 deg rejected!
        let far_prop = WorldPropCandidate {
            transform: TransformPod::from_glam(Vec3::new(0.0, 0.35, 0.0), Quat::IDENTITY),
            ..prop
        };
        assert!(scanner
            .scan(
                &actor,
                &world,
                &catalog,
                &[far_prop],
                &[],
                None,
                None,
                AffordanceScanContext { dt: 0.30, ..with_intent }
            )
            .is_none());

        let twisted_actor = make_actor(Vec3::ZERO, 30.0f32.to_radians());
        assert!(scanner
            .scan(
                &twisted_actor,
                &world,
                &catalog,
                &[prop],
                &[],
                None,
                None,
                AffordanceScanContext { dt: 0.30, ..with_intent }
            )
            .is_none());

        // Rule #4: Hit / Parry combat window suppresses!
        let parry_ctx = AffordanceScanContext { dt: 0.30, ..with_intent }
            .from_action_windows(&[ActionWindowKind::Parry]);
        assert!(scanner
            .scan(&actor, &world, &catalog, &[prop], &[], None, None, parry_ctx)
            .is_none());

        // Rule #5: Strict precedence Level 2 > Level 1 > Level 0!
        let level2_ctx = AffordanceScanContext {
            active_priority: ContactPriorityLevel::Level2ExplicitScene,
            dt: 0.30,
            ..with_intent
        };
        assert!(scanner
            .scan(&actor, &world, &catalog, &[prop], &[], None, None, level2_ctx)
            .is_none());
    }

    #[test]
    fn cross_probe_detects_flat_wall_and_tree_trunk_while_rejecting_thin_lamppost() {
        let mk_hit = |pos: [f32; 3], normal: [f32; 3]| -> Option<WorldProbeHit> {
            Some(WorldProbeHit {
                position: pos,
                normal,
                distance: 0.3,
                hit_entity: None,
                entity_kind: ProbeEntityKind::StaticWorld,
                entity_transform: None,
                material_hash: 0,
            })
        };

        // 1. Flat vertical wall: span = 0.64 m >= 0.60 m, normal spread = 0 deg < 5 deg.
        let wall_hits = [
            mk_hit([0.0, 0.3, 1.52], [0.0, -1.0, 0.0]),
            mk_hit([0.0, 0.3, 0.88], [0.0, -1.0, 0.0]),
            mk_hit([-0.32, 0.3, 1.20], [0.0, -1.0, 0.0]),
            mk_hit([0.32, 0.3, 1.20], [0.0, -1.0, 0.0]),
        ];
        let wall = classify_wall_or_tree_cross_probes(&wall_hits, None).expect("flat wall");
        assert_eq!(wall.tier, AffordanceTier::GeometryWall);
        assert_eq!(wall.kind, AffordanceKind::WallLean);

        // 2. Thin lamppost (diameter 0.12 m < 0.16 m) MUST BE REJECTED!
        let pole_hits = [
            mk_hit([0.0, 0.3, 1.52], [0.0, -1.0, 0.0]),
            mk_hit([0.0, 0.3, 0.88], [0.0, -1.0, 0.0]),
            None,
            None,
        ];
        assert!(
            classify_wall_or_tree_cross_probes(&pole_hits, Some(0.12)).is_none(),
            "thin lamppost < 0.16 m must be rejected"
        );
        // Also reject curved flanking probes matching a 0.12 m cylinder (R = 0.06 m).
        let a = 30.0f32.to_radians();
        let r_pole = 0.06f32;
        let curved_pole_hits = [
            mk_hit([0.0, 0.30, 1.52], [0.0, -1.0, 0.0]),
            mk_hit([0.0, 0.30, 0.88], [0.0, -1.0, 0.0]),
            mk_hit([-r_pole * a.sin(), 0.30 + r_pole * (1.0 - a.cos()), 1.20], [-a.sin(), -a.cos(), 0.0]),
            mk_hit([r_pole * a.sin(), 0.30 + r_pole * (1.0 - a.cos()), 1.20], [a.sin(), -a.cos(), 0.0]),
        ];
        assert!(
            classify_wall_or_tree_cross_probes(&curved_pole_hits, None).is_none(),
            "curved 0.12 m pole must be rejected"
        );

        // 3. Tree trunk (diameter 0.44 m >= 0.28 m) accepted as GeometryTree!
        let r_tree = 0.22f32;
        let tree_hits = [
            mk_hit([0.0, 0.30, 1.52], [0.0, -1.0, 0.0]),
            mk_hit([0.0, 0.30, 0.88], [0.0, -1.0, 0.0]),
            mk_hit([-r_tree * a.sin(), 0.30 + r_tree * (1.0 - a.cos()), 1.20], [-a.sin(), -a.cos(), 0.0]),
            mk_hit([r_tree * a.sin(), 0.30 + r_tree * (1.0 - a.cos()), 1.20], [a.sin(), -a.cos(), 0.0]),
        ];
        let tree = classify_wall_or_tree_cross_probes(&tree_hits, None).expect("tree trunk");
        assert_eq!(tree.tier, AffordanceTier::GeometryTree);
        assert_eq!(tree.kind, AffordanceKind::TreeLean);
        assert!(tree.estimated_diameter_m.unwrap() >= TREE_MIN_DIAMETER_M);

        // 4. Moving vehicle bonnet preserves parent_entity and parent_bone_hash.
        let veh = VehicleSnapshot {
            handle: EntityHandle::new(900, 2),
            model_hash: 0xCAFE,
            class_hash: 0,
            root: TransformPod::from_glam(Vec3::new(10.0, 2.25, 0.0), Quat::IDENTITY),
            velocity: [5.0, 0.0, 0.0],
            bounds_half_extents: [0.95, 2.15, 0.72],
            seat_count: 4,
            occupants: Vec::new(),
            engine_running: true,
            locked: false,
            health_norm: 1.0,
            plate_hash: 0,
        };
        let bonnet = resolve_vehicle_bone_anchor(&veh, VehicleAnchorBone::Bonnet);
        assert_eq!(bonnet.tier, AffordanceTier::VehicleBone);
        assert_eq!(bonnet.kind, AffordanceKind::VehicleBonnet);
        assert_eq!(bonnet.parent_entity, Some(veh.handle));
        assert_eq!(bonnet.parent_bone_hash, joaat("bonnet"));
    }

    #[test]
    fn perceived_affordance_staging_matches_all_manifest_anchors_and_respects_obstacles() {
        use backlot_bridge::ObstacleKind;

        let make_aff = |id: u64, kind: &str, edge: [f32; 3], normal: [f32; 3], h: f32, span: f32| {
            PerceivedAffordance {
                id,
                kind: kind.to_string(),
                edge_world: edge,
                normal,
                height_above_ground_m: h,
                free_depth_m: 1.2,
                span_m: span,
                parent_entity: Some(EntityHandle::new(100 + id as u32, 1)),
            }
        };

        // 1. Every requested manifest anchor category resolves cleanly with aligned yaw & standoff.
        let anchor_cases = [
            ("wall", "wall", AffordanceKind::WallLean, 1.10, 2.0),
            ("bench", "bench", AffordanceKind::Bench, 0.45, 1.6),
            ("seat", "seat", AffordanceKind::Seat, 0.46, 0.55),
            ("chair", "chair", AffordanceKind::Seat, 0.46, 0.55),
            ("counter", "counter", AffordanceKind::BarCounter, 0.95, 1.8),
            ("table", "table", AffordanceKind::Table, 0.78, 1.4),
            ("ledge", "ledge", AffordanceKind::BarCounter, 0.85, 1.8),
            ("bed", "bed", AffordanceKind::Bed, 0.55, 2.0),
            ("vehicle", "vehicle_bonnet", AffordanceKind::VehicleBonnet, 0.88, 1.8),
        ];
        for (idx, &(req, per_kind, expected_kind, surf_h, span)) in anchor_cases.iter().enumerate() {
            let aff = make_aff(idx as u64 + 1, per_kind, [0.0, 1.0, surf_h], [0.0, -1.0, 0.0], surf_h, span);
            let perception = WorldPerceptionSnapshot {
                affordances: vec![aff.clone()],
                // Include owning prop's own OBB right behind edge — must NOT falsely reject!
                obstacles: vec![WorldObstacle {
                    entity: aff.parent_entity,
                    kind: ObstacleKind::Furniture,
                    center_world: [0.0, 1.35, surf_h * 0.5],
                    half_extents: [0.6, 0.35, surf_h * 0.5],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    nearest_dist_m: 0.4,
                    normal_toward_actor: [0.0, -1.0, 0.0],
                }],
                ..Default::default()
            };

            let snap = resolve_perceived_affordance_staging(
                &[req.to_string()],
                [0.10, 0.20, 0.0],
                0.0,
                &perception,
            )
            .unwrap_or_else(|| panic!("expected anchor `{req}` to match `{per_kind}`"));
            assert_eq!(snap.affordance_id, idx as u64 + 1);
            assert_eq!(snap.matched_anchor, req);
            assert_eq!(snap.kind, expected_kind);
            assert!((snap.snapped_origin[2] - 0.0).abs() < 1e-4);
            // Normal is (0, -1, 0) => canonical -Y forward yaw = 0 rad.
            assert!(snap.snapped_yaw_rad.abs() < 1e-4);
            assert!(snap.snapped_origin[1] < 1.0 - 0.25, "must stand off in front of edge");
        }

        // 2. Open-ground scenes must NOT hijack onto nearby wall affordances.
        let wall_perception = WorldPerceptionSnapshot {
            affordances: vec![make_aff(10, "wall", [0.0, 1.0, 1.2], [0.0, -1.0, 0.0], 1.2, 3.0)],
            ..Default::default()
        };
        assert!(resolve_perceived_affordance_staging(
            &["open_ground".to_string()],
            [0.0, 0.0, 0.0],
            0.0,
            &wall_perception,
        )
        .is_none());

        // 3. Obstacle directly blocking the nearest point on a long wall causes smooth lateral
        //    slide along the wall span to a clear spot (>= 0.32 m clearance).
        let blocked_wall = WorldPerceptionSnapshot {
            affordances: vec![make_aff(20, "wall", [0.0, 1.0, 1.2], [0.0, -1.0, 0.0], 1.2, 3.0)],
            obstacles: vec![WorldObstacle {
                entity: Some(EntityHandle::new(555, 1)),
                kind: ObstacleKind::Prop,
                center_world: [0.0, 0.62, 0.5],
                half_extents: [0.22, 0.22, 0.5],
                rotation: [0.0, 0.0, 0.0, 1.0],
                nearest_dist_m: 0.1,
                normal_toward_actor: [0.0, -1.0, 0.0],
            }],
            ..Default::default()
        };
        let slid = resolve_perceived_affordance_staging(
            &["wall".to_string()],
            [0.0, 0.20, 0.0],
            0.0,
            &blocked_wall,
        )
        .expect("must slide laterally around obstacle on wide wall");
        assert!(
            slid.snapped_origin[0].abs() > 0.40,
            "expected lateral slide away from crate at x=0, got {:?}",
            slid.snapped_origin
        );
        assert!(
            slid.obstacle_clearance_m >= PERCEIVED_AFFORDANCE_MIN_CLEARANCE_M,
            "clearance {:.3} m < min {:.3} m",
            slid.obstacle_clearance_m,
            PERCEIVED_AFFORDANCE_MIN_CLEARANCE_M
        );

        // 4. Completely obstructed narrow chair is skipped in favor of a clear second chair.
        let two_chairs = WorldPerceptionSnapshot {
            affordances: vec![
                make_aff(31, "chair", [0.0, 0.8, 0.45], [0.0, -1.0, 0.0], 0.45, 0.55),
                make_aff(32, "chair", [1.5, 0.8, 0.45], [0.0, -1.0, 0.0], 0.45, 0.55),
            ],
            obstacles: vec![WorldObstacle {
                entity: Some(EntityHandle::new(777, 1)),
                kind: ObstacleKind::Prop,
                center_world: [0.0, 0.45, 0.5],
                half_extents: [0.40, 0.40, 0.5],
                rotation: [0.0, 0.0, 0.0, 1.0],
                nearest_dist_m: 0.05,
                normal_toward_actor: [0.0, -1.0, 0.0],
            }],
            ..Default::default()
        };
        let picked = resolve_perceived_affordance_staging(
            &["seat".to_string()],
            [0.0, 0.1, 0.0],
            0.0,
            &two_chairs,
        )
        .expect("must skip blocked chair and snap to clear chair #32");
        assert_eq!(picked.affordance_id, 32);
        assert!(picked.obstacle_clearance_m >= PERCEIVED_AFFORDANCE_MIN_CLEARANCE_M);
    }

    #[test]
    fn cross_probes_reject_90deg_box_corners_and_ransac_classifies_4cm_pipe_tree_and_wall() {
        let hit = |pos: [f32; 3], norm: [f32; 3]| WorldProbeHit {
            position: pos,
            normal: norm,
            distance: 0.5,
            hit_entity: None,
            entity_kind: backlot_bridge::ProbeEntityKind::StaticWorld,
            entity_transform: None,
            material_hash: 0,
        };
        // A 90-degree building corner where left hits `-Y` face and right hits `+X` face:
        // must NOT trigger TreeLean!
        let corner_cross = [
            Some(hit([0.0, 0.30, 1.40], [0.0, -1.0, 0.0])),
            Some(hit([0.0, 0.30, 0.75], [0.0, -1.0, 0.0])),
            Some(hit([-0.22, 0.30, 1.08], [0.0, -1.0, 0.0])),
            Some(hit([0.22, 0.52, 1.08], [1.0, 0.0, 0.0])),
        ];
        assert!(
            classify_wall_or_tree_cross_probes(&corner_cross, None).is_none(),
            "90-deg box corner must not classify as TreeLean"
        );

        // RANSAC probe cluster on a thin 4 cm pipe (`r = 0.020 m`):
        let pipe_center = Vec3::new(1.0, 2.0, 1.0);
        let pipe_hits: Vec<WorldProbeHit> = [-70.0_f32, -35.0, 0.0, 35.0, 70.0]
            .into_iter()
            .map(|deg| {
                let rad = deg.to_radians();
                let n = Vec3::new(rad.sin(), rad.cos(), 0.0).normalize();
                hit((pipe_center + n * 0.020).to_array(), n.to_array())
            })
            .collect();
        let res = classify_surface_probes_ransac(&pipe_hits).expect("pipe must classify");
        assert_eq!(res.kind, AffordanceKind::TreeLean);
        assert!((res.estimated_diameter_m.unwrap() - 0.040).abs() < 0.004);
    }
}
