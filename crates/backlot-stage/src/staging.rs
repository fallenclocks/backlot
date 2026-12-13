//! Epic #34 Phase 1B — Contextual-First Open-World Staging & Clean Scenario Extraction Planner.
//!
//! Implements Locked Decision #4 from `docs-internal/adr/ADR_EPIC34_GATE0_NATIVE_SCENE_AUTHORITY.md`:
//! 1. **Contextual-First:** If the scene allows furniture/surface anchors and a matching perceived
//!    affordance (or live seated scenario NPC) is present, anchor the scene to that affordance,
//!    record `ignore_entity` so obstacle repulsion never fights the furniture prop itself, and
//!    place partners on the clear approach side facing inward.
//! 2. **Clean Extraction -> Open Island (`>= 0.80 m` clearance within `6.0 m`):** If any actor is
//!    prop-attached or in an incompatible world scenario (`USING_SCENARIO | ATTACHED_TO_PROP`),
//!    emit an atomic [`ScenarioExtractionAction`] (`CLEAR_PED_TASKS_IMMEDIATELY` + obstacle-free
//!    `+0.55 m` front-normal step-out) and route to the nearest open island (straight-line walk
//!    ONLY when `dist <= 1.8 m` with unobstructed horizontal OBB LOS; navmesh otherwise).
//! 3. **Clean Decline:** When real world perception obstacles block every contextual and open-island
//!    candidate within `6.0 m`, decline cleanly rather than clipping actors into walls or tables.

use backlot_bridge::{
    ActorSnapshot, ActorStateFlags, EntityHandle, WorldObstacle, WorldPerceptionSnapshot,
    WorldSnapshot,
};
use glam::{Quat, Vec3};

use crate::affordance::{resolve_perceived_affordance_staging, PerceivedAffordanceSnap};

/// Minimum unobstructed horizontal clearance radius (m) required around an open-island center.
pub const OPEN_ISLAND_MIN_CLEARANCE_M: f32 = 0.80;
/// Maximum horizontal search radius (m) from scene midpoint when looking for an open island.
pub const OPEN_ISLAND_MAX_SEARCH_M: f32 = 6.0;
/// Maximum straight-line approach distance (m); beyond this (or if an OBB blocks LOS), use navmesh.
pub const STRAIGHT_LINE_MAX_DIST_M: f32 = 1.8;
/// Default forward step-out distance (m) to clear seat/bench geometry after `CLEAR_PED_TASKS_IMMEDIATELY`.
pub const SCENARIO_STEP_OUT_M: f32 = 0.55;

/// Configuration parameters for [`plan_open_world_staging`].
#[derive(Debug, Clone, Copy)]
pub struct OpenWorldStagingConfig {
    pub min_clearance_m: f32,
    pub max_search_m: f32,
    pub straight_line_max_dist_m: f32,
    pub step_out_m: f32,
    pub max_slope_deg: f32,
}

impl Default for OpenWorldStagingConfig {
    fn default() -> Self {
        Self {
            min_clearance_m: OPEN_ISLAND_MIN_CLEARANCE_M,
            max_search_m: OPEN_ISLAND_MAX_SEARCH_M,
            straight_line_max_dist_m: STRAIGHT_LINE_MAX_DIST_M,
            step_out_m: SCENARIO_STEP_OUT_M,
            max_slope_deg: 28.0,
        }
    }
}

/// Atomic scenario/prop-attachment extraction command planned for one actor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScenarioExtractionAction {
    pub actor: EntityHandle,
    pub step_out_pos: Option<[f32; 3]>,
    pub heading_rad: f32,
}

/// Result of pre-flight open-world staging resolution.
#[derive(Debug, Clone)]
pub enum OpenWorldStagingDecision {
    /// Keep the scene anchored contextually on a matched furniture/surface affordance.
    ContextualInPlace {
        affordance: PerceivedAffordanceSnap,
        anchor_actor: Option<EntityHandle>,
        ignore_entity: Option<EntityHandle>,
        extractions: Vec<ScenarioExtractionAction>,
    },
    /// Stage on a verified obstacle-free open island (`>= min_clearance_m` within `max_search_m`).
    OpenIsland {
        center: [f32; 3],
        yaw_rad: f32,
        clearance_m: f32,
        use_straight_line: bool,
        extractions: Vec<ScenarioExtractionAction>,
    },
    /// No unobstructed contextual or open-island staging exists within `max_search_m`.
    Declined { reason: String },
}

#[inline]
fn obb_horizontal_signed_dist(p: Vec3, z_lo: f32, z_hi: f32, obs: &WorldObstacle) -> Option<f32> {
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
    let local = rot.inverse() * (Vec3::new(p.x, p.y, sample_z) - center);
    let dx = local.x.abs() - half.x;
    let dy = local.y.abs() - half.y;
    let dist = if dx > 0.0 || dy > 0.0 {
        dx.max(0.0).hypot(dy.max(0.0))
    } else {
        dx.max(dy)
    };
    dist.is_finite().then_some(dist)
}

/// Compute minimum horizontal signed distance from `pos` to all perceived obstacles
/// (ignoring `ignore_entity` when specified). Returns `10.0` if no obstacles overlap the actor's Z band.
pub fn horizontal_obstacle_clearance_m(
    pos: Vec3,
    obstacles: &[WorldObstacle],
    ignore_entity: Option<EntityHandle>,
) -> f32 {
    let z_lo = pos.z + 0.08;
    let z_hi = pos.z + 1.80;
    let mut min_d = 10.0f32;
    for obs in obstacles {
        if let (Some(ign), Some(ent)) = (ignore_entity, obs.entity) {
            if ign == ent {
                continue;
            }
        }
        if let Some(d) = obb_horizontal_signed_dist(pos, z_lo, z_hi, obs) {
            min_d = min_d.min(d);
        }
    }
    min_d
}

/// Returns `true` when the straight horizontal segment `[a, b]` has clear OBB line-of-sight
/// (minimum clearance `>= 0.28 m` along interior samples).
pub fn has_clear_horizontal_los(
    a: Vec3,
    b: Vec3,
    obstacles: &[WorldObstacle],
    ignore_entity: Option<EntityHandle>,
) -> bool {
    let dist = (b.x - a.x).hypot(b.y - a.y);
    if dist <= 0.10 {
        return true;
    }
    let steps = ((dist / 0.25).ceil() as usize).clamp(2, 24);
    for i in 1..steps {
        let t = i as f32 / steps as f32;
        let p = a.lerp(b, t);
        if horizontal_obstacle_clearance_m(p, obstacles, ignore_entity) < 0.28 {
            return false;
        }
    }
    true
}

/// Compute a safe step-out position clear of seat/bench geometry for an attached scenario actor.
pub fn compute_scenario_step_out(
    actor: &ActorSnapshot,
    obstacles: &[WorldObstacle],
    step_out_m: f32,
) -> ScenarioExtractionAction {
    let pos = actor.root.position_vec3();
    let rot = actor.root.rotation_quat();
    let (yaw_z, _, _) = rot.to_euler(glam::EulerRot::ZXY);
    let fwd = {
        let f = rot * Vec3::NEG_Y;
        let v = Vec3::new(f.x, f.y, 0.0);
        v.try_normalize().unwrap_or(Vec3::NEG_Y)
    };

    // Only apply a spatial step-out when the actor is actually prop-attached or inside an obstacle;
    // standing scenario NPCs (e.g., leaning/smoking in open space) just need task clear.
    let needs_step_out = actor.flags.contains(ActorStateFlags::ATTACHED_TO_PROP)
        || horizontal_obstacle_clearance_m(pos, obstacles, None) < 0.35;
    if !needs_step_out {
        return ScenarioExtractionAction {
            actor: actor.handle,
            step_out_pos: None,
            heading_rad: yaw_z,
        };
    }

    let step = step_out_m.clamp(0.35, 1.0);
    let mut best_pos = Vec3::new(pos.x + fwd.x * step, pos.y + fwd.y * step, pos.z);
    let mut best_clear = horizontal_obstacle_clearance_m(best_pos, obstacles, None);
    let mut best_yaw = yaw_z;

    if best_clear < 0.45 {
        for deg in [35.0f32, -35.0, 70.0, -70.0, 115.0, -115.0, 180.0] {
            let dir = (Quat::from_rotation_z(deg.to_radians()) * fwd).normalize_or_zero();
            let cand = Vec3::new(pos.x + dir.x * step, pos.y + dir.y * step, pos.z);
            let cl = horizontal_obstacle_clearance_m(cand, obstacles, None);
            if cl > best_clear {
                best_clear = cl;
                best_pos = cand;
                best_yaw = dir.x.atan2(-dir.y);
            }
        }
    }

    ScenarioExtractionAction {
        actor: actor.handle,
        step_out_pos: Some(best_pos.to_array()),
        heading_rad: best_yaw,
    }
}

/// Plan open-world staging for a set of bound actors:
/// 1) Contextual-First on a matching furniture/surface affordance,
/// 2) Clean extraction + navmesh/straight-line route to an open island (`>= 0.80 m` within `6.0 m`),
/// 3) Clean decline when blocked by real world obstacles.
pub fn plan_open_world_staging(
    allowed_anchors: &[String],
    bound_actors: &[EntityHandle],
    world: &WorldSnapshot,
    cfg: &OpenWorldStagingConfig,
) -> OpenWorldStagingDecision {
    plan_open_world_staging_at(allowed_anchors, bound_actors, world, cfg, None)
}

/// [`plan_open_world_staging`] with an explicit open-island search origin.
///
/// The midpoint of the bound actors is only where the scene will be staged when nobody has to
/// walk. When one actor approaches the other from a distance the pair ends up next to the
/// stationary actor, so the caller passes that predicted staging midpoint as `stage_origin` and
/// the open-island search (clearance test, ring candidates and the returned `center`) is made
/// around the place the pair will actually stand. `None` searches around the actors' midpoint.
/// Contextual furniture matching and scenario extraction are unaffected by `stage_origin`.
pub fn plan_open_world_staging_at(
    allowed_anchors: &[String],
    bound_actors: &[EntityHandle],
    world: &WorldSnapshot,
    cfg: &OpenWorldStagingConfig,
    stage_origin: Option<Vec3>,
) -> OpenWorldStagingDecision {
    let mut snaps: Vec<&ActorSnapshot> = Vec::with_capacity(bound_actors.len());
    for &h in bound_actors {
        if let Some(a) = world.actors.iter().find(|a| a.handle == h) {
            snaps.push(a);
        }
    }
    if snaps.is_empty() {
        return OpenWorldStagingDecision::OpenIsland {
            center: [0.0; 3],
            yaw_rad: 0.0,
            clearance_m: 10.0,
            use_straight_line: true,
            extractions: Vec::new(),
        };
    }

    let mut midpoint = Vec3::ZERO;
    for a in &snaps {
        midpoint += a.root.position_vec3();
    }
    midpoint /= snaps.len() as f32;
    let first_rot = snaps[0].root.rotation_quat();
    let (base_yaw, _, _) = first_rot.to_euler(glam::EulerRot::ZXY);

    let perception: &WorldPerceptionSnapshot = &world.world_perception;
    let non_ground_anchors: Vec<String> = allowed_anchors
        .iter()
        .filter(|a| !a.eq_ignore_ascii_case("open_ground"))
        .cloned()
        .collect();

    // 1. Contextual-First: match a non-ground furniture/surface affordance when the scene allows it.
    if !non_ground_anchors.is_empty() && !perception.affordances.is_empty() {
        // Prefer anchoring around an actor who is already in a scenario/seated if present.
        let scenario_actor = snaps.iter().copied().find(|a| {
            a.flags
                .intersects(ActorStateFlags::USING_SCENARIO | ActorStateFlags::ATTACHED_TO_PROP)
        });
        let search_origin = scenario_actor
            .map(|a| a.root.position_vec3().to_array())
            .unwrap_or_else(|| midpoint.to_array());
        if let Some(aff_snap) = resolve_perceived_affordance_staging(
            &non_ground_anchors,
            search_origin,
            base_yaw,
            perception,
        ) {
            // Keep the seated/anchor actor on the matched furniture prop (no spurious extraction!),
            // and extract only *other* actors who are stuck in unrelated scenarios.
            let anchor_handle = scenario_actor.map(|a| a.handle);
            let mut extractions = Vec::new();
            for a in &snaps {
                if Some(a.handle) == anchor_handle {
                    continue;
                }
                if a.flags
                    .intersects(ActorStateFlags::USING_SCENARIO | ActorStateFlags::ATTACHED_TO_PROP)
                {
                    extractions.push(compute_scenario_step_out(
                        a,
                        &perception.obstacles,
                        cfg.step_out_m,
                    ));
                }
            }
            return OpenWorldStagingDecision::ContextualInPlace {
                ignore_entity: aff_snap.parent_entity,
                affordance: aff_snap,
                anchor_actor: anchor_handle,
                extractions,
            };
        }
    }

    // Collect scenario/prop extractions for any bound actor currently locked in a world scenario.
    let mut extractions = Vec::new();
    for a in &snaps {
        if a.flags
            .intersects(ActorStateFlags::USING_SCENARIO | ActorStateFlags::ATTACHED_TO_PROP)
        {
            extractions.push(compute_scenario_step_out(
                a,
                &perception.obstacles,
                cfg.step_out_m,
            ));
        }
    }

    // Open-ground staging is searched around the place the pair will actually stand.
    let midpoint = stage_origin.filter(|p| p.is_finite()).unwrap_or(midpoint);

    // Fast path: when no perception obstacles are populated (minimal unit tests or wide open terrain),
    // stage immediately in-place at midpoint.
    if perception.obstacles.is_empty() {
        return OpenWorldStagingDecision::OpenIsland {
            center: midpoint.to_array(),
            yaw_rad: base_yaw,
            clearance_m: 10.0,
            use_straight_line: true,
            extractions,
        };
    }

    // 2. Open-Island Search: concentric rings up to `max_search_m` (`6.0 m`) requiring
    //    `clearance >= min_clearance_m` (`0.80 m`)!
    let mut best: Option<(f32, Vec3, f32)> = None;
    let rings = [0.0f32, 0.75, 1.50, 2.50, 3.75, 5.00, cfg.max_search_m];
    for &r in &rings {
        if r > cfg.max_search_m + 1e-4 {
            continue;
        }
        let samples = if r <= 1e-4 { 1 } else { 12 };
        for k in 0..samples {
            let ang = base_yaw + (k as f32) * (std::f32::consts::TAU / samples as f32);
            let cand = Vec3::new(midpoint.x + r * ang.cos(), midpoint.y + r * ang.sin(), midpoint.z);
            let clear = horizontal_obstacle_clearance_m(cand, &perception.obstacles, None);
            if clear >= cfg.min_clearance_m {
                // Prefer closest valid open island with a gentle clearance bonus
                let cost = r - clear.min(2.0) * 0.12;
                if best.is_none_or(|(best_cost, _, _)| cost < best_cost) {
                    best = Some((cost, cand, clear));
                }
            }
        }
        // Stop expanding rings once we found a clean island on an inner ring
        if best.is_some() {
            break;
        }
    }

    if let Some((_, center, clearance_m)) = best {
        // Straight-line walk ONLY when ALL actors are within `1.8 m` AND have clear horizontal OBB LOS!
        let use_straight_line = snaps.iter().all(|a| {
            let p = a.root.position_vec3();
            let d = (center.x - p.x).hypot(center.y - p.y);
            d <= cfg.straight_line_max_dist_m
                && has_clear_horizontal_los(p, center, &perception.obstacles, None)
        });
        return OpenWorldStagingDecision::OpenIsland {
            center: center.to_array(),
            yaw_rad: base_yaw,
            clearance_m,
            use_straight_line,
            extractions,
        };
    }

    // 3. Clean Decline: every candidate within `6.0 m` lacks `0.80 m` clearance.
    OpenWorldStagingDecision::Declined {
        reason: format!(
            "no unobstructed contextual anchor or >= {:.2} m open island within {:.1} m",
            cfg.min_clearance_m, cfg.max_search_m
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::{
        perception::ObstacleKind, AnatomyIdentityKey, PerceivedAffordance, SkeletonMetrics,
        TransformPod, WearableFlags,
    };

    fn make_actor(raw: u32, pos: [f32; 3], yaw_rad: f32, flags: ActorStateFlags) -> ActorSnapshot {
        let q = Quat::from_rotation_z(yaw_rad).normalize();
        ActorSnapshot {
            handle: EntityHandle::new(raw, 1),
            actor_seed: u64::from(raw),
            archetype_hash: 0,
            root: TransformPod {
                position: pos,
                rotation: [q.x, q.y, q.z, q.w],
            },
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags,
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

    fn make_box_obstacle(
        _id: u64,
        entity: Option<EntityHandle>,
        center: [f32; 3],
        half: [f32; 3],
    ) -> WorldObstacle {
        WorldObstacle {
            entity,
            kind: ObstacleKind::Prop,
            center_world: center,
            half_extents: half,
            rotation: [0.0, 0.0, 0.0, 1.0],
            nearest_dist_m: 0.5,
            normal_toward_actor: [0.0, -1.0, 0.0],
        }
    }

    #[test]
    fn contextual_first_keeps_seated_npc_and_ignores_bench_obb() {
        let bench_ent = EntityHandle::new(500, 1);
        let player = make_actor(1, [0.0, -0.9, 0.0], 0.0, ActorStateFlags::IS_PLAYER);
        let seated_npc = make_actor(
            2,
            [0.0, 0.0, 0.0],
            0.0,
            ActorStateFlags::USING_SCENARIO | ActorStateFlags::ATTACHED_TO_PROP,
        );
        let mut world = WorldSnapshot::default();
        world.actors.push(player);
        world.actors.push(seated_npc);
        world.world_perception.affordances.push(PerceivedAffordance {
            id: 77,
            kind: "bench".to_string(),
            edge_world: [0.0, 0.0, 0.48],
            normal: [0.0, -1.0, 0.0],
            height_above_ground_m: 0.48,
            span_m: 1.6,
            free_depth_m: 1.4,
            parent_entity: Some(bench_ent),
        });
        world.world_perception.obstacles.push(make_box_obstacle(
            1,
            Some(bench_ent),
            [0.0, 0.15, 0.40],
            [0.80, 0.28, 0.40],
        ));

        let dec = plan_open_world_staging(
            &["bench".to_string(), "open_ground".to_string()],
            &[EntityHandle::new(1, 1), EntityHandle::new(2, 1)],
            &world,
            &OpenWorldStagingConfig::default(),
        );
        match dec {
            OpenWorldStagingDecision::ContextualInPlace {
                anchor_actor,
                ignore_entity,
                extractions,
                ..
            } => {
                assert_eq!(anchor_actor, Some(EntityHandle::new(2, 1)));
                assert_eq!(ignore_entity, Some(bench_ent));
                assert!(
                    extractions.is_empty(),
                    "seated anchor actor must stay in place for contextual scene"
                );
            }
            other => panic!("expected ContextualInPlace, got {other:?}"),
        }
    }

    #[test]
    fn incompatible_attached_scenario_extracts_and_routes_to_open_island() {
        let bench_ent = EntityHandle::new(501, 1);
        let player = make_actor(1, [0.0, -1.0, 0.0], 0.0, ActorStateFlags::IS_PLAYER);
        let attached_npc = make_actor(
            2,
            [0.0, 0.0, 0.0],
            0.0,
            ActorStateFlags::USING_SCENARIO | ActorStateFlags::ATTACHED_TO_PROP,
        );
        let mut world = WorldSnapshot::default();
        world.actors.push(player);
        world.actors.push(attached_npc);
        // Large table right at midpoint blocks in-place open-ground staging
        world.world_perception.obstacles.push(make_box_obstacle(
            10,
            Some(bench_ent),
            [0.0, -0.3, 0.45],
            [0.75, 0.55, 0.45],
        ));

        let dec = plan_open_world_staging(
            &["open_ground".to_string()],
            &[EntityHandle::new(1, 1), EntityHandle::new(2, 1)],
            &world,
            &OpenWorldStagingConfig::default(),
        );
        match dec {
            OpenWorldStagingDecision::OpenIsland {
                clearance_m,
                extractions,
                use_straight_line,
                ..
            } => {
                assert!(clearance_m >= OPEN_ISLAND_MIN_CLEARANCE_M);
                assert_eq!(extractions.len(), 1);
                assert_eq!(extractions[0].actor, EntityHandle::new(2, 1));
                assert!(
                    extractions[0].step_out_pos.is_some(),
                    "prop-attached actor must receive a clear step-out coordinate"
                );
                let _ = use_straight_line;
            }
            other => panic!("expected OpenIsland, got {other:?}"),
        }
    }

    #[test]
    fn boxed_in_clutter_within_6m_declines_cleanly() {
        let player = make_actor(1, [0.0, 0.0, 0.0], 0.0, ActorStateFlags::IS_PLAYER);
        let npc = make_actor(2, [0.6, 0.0, 0.0], 0.0, ActorStateFlags::empty());
        let mut world = WorldSnapshot::default();
        world.actors.push(player);
        world.actors.push(npc);
        // Enclosing solid obstacle covering the entire 7 m radius
        world.world_perception.obstacles.push(make_box_obstacle(
            99,
            None,
            [0.0, 0.0, 1.0],
            [7.5, 7.5, 1.0],
        ));

        let dec = plan_open_world_staging(
            &["open_ground".to_string()],
            &[EntityHandle::new(1, 1), EntityHandle::new(2, 1)],
            &world,
            &OpenWorldStagingConfig::default(),
        );
        assert!(matches!(dec, OpenWorldStagingDecision::Declined { .. }));
    }
}
