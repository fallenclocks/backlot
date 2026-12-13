//! Replay observed capsule axes against a fixed set of world-space boxes.
//! Between ticks only linear motion of corresponding endpoints is checked.
use super::clearance::{capsule_obb_clearance_m, swept_capsule_obb_check, SweepCheck};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Deserialize, PartialEq)]
struct Identity {
    prop_raw: u64,
    attachment_seq: u64,
    player_raw: u64,
    player_generation: u64,
}

#[derive(Deserialize)]
struct Geometry<'a> {
    source: &'a str,
    frame: &'a str,
    #[serde(flatten)]
    identity: Identity,
    radius_m: f64,
}

#[derive(Deserialize)]
struct Obstacle {
    id: u64,
    center_world: [f64; 3],
    half_extents: [f64; 3],
    rotation: [f64; 4],
}

#[derive(Deserialize)]
struct Sample {
    tick: u64,
    obstacle_scan_tick: u64,
    pose_tick: u64,
    coverage_complete: bool,
    #[serde(flatten)]
    identity: Identity,
    axis_world_m: [[f64; 3]; 2],
    obstacle_clearance_mm: f64,
}

fn obstacles(value: &Value) -> Result<Vec<Obstacle>, String> {
    let entries = value
        .as_array()
        .filter(|a| (1..=32).contains(&a.len()))
        .ok_or("geometry.obstacles must contain 1..=32 static boxes")?;
    let mut ids = HashSet::new();
    let mut boxes = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let label = format!("geometry.obstacles[{i}]");
        if !entry.is_object() {
            return Err(format!("{label} must be an object"));
        }
        let b = Obstacle::deserialize(entry).map_err(|e| format!("{label}: {e}"))?;
        if b.id == 0 || !ids.insert(b.id) {
            return Err(format!("{label} requires a unique positive id"));
        }
        if !b.center_world.iter().all(|v| v.is_finite())
            || !b.half_extents.iter().all(|&v| v.is_finite() && v > 0.0)
        {
            return Err(format!(
                "{label} requires finite center_world and positive finite half_extents"
            ));
        }
        let norm = b.rotation.iter().map(|v| v * v).sum::<f64>().sqrt();
        if !norm.is_finite() || (norm - 1.0).abs() > 1e-3 + f64::EPSILON {
            return Err(format!("{label}.rotation must be a unit xyzw quaternion"));
        }
        boxes.push(b);
    }
    Ok(boxes)
}

pub(super) fn validate(root: &Value, samples: &[Value]) -> Result<(), String> {
    let target = root["target_raw"]
        .as_u64()
        .filter(|&v| v > 0)
        .ok_or("expected positive target_raw")?;
    let data = &root["geometry"];
    if !data.is_object() {
        return Err("missing or malformed geometry object".into());
    }
    let g = Geometry::deserialize(data).map_err(|e| format!("geometry: {e}"))?;
    if g.source.trim().is_empty() || g.frame != "world_m" {
        return Err("geometry requires a nonblank source and frame world_m".into());
    }
    let id = &g.identity;
    if [
        id.prop_raw,
        id.player_raw,
        id.attachment_seq,
        id.player_generation,
    ]
    .contains(&0)
        || id.prop_raw == id.player_raw
        || [id.prop_raw, id.player_raw].contains(&target)
    {
        return Err("geometry requires positive identities, sequence and generation with distinct prop, player and target".into());
    }
    if !g.radius_m.is_finite() || g.radius_m <= 0.0 {
        return Err("geometry.radius_m must be positive and finite".into());
    }
    let boxes = obstacles(&data["obstacles"])?;
    if samples.is_empty() {
        return Err("geometry replay requires samples".into());
    }
    let mut previous: Option<Sample> = None;
    let mut shortest = f64::INFINITY;
    let mut longest = 0.0_f64;
    for (i, value) in samples.iter().enumerate() {
        if !value.is_object() {
            return Err(format!("samples[{i}] must be an object"));
        }
        let s = Sample::deserialize(value).map_err(|e| format!("samples[{i}]: {e}"))?;
        if s.identity != g.identity {
            return Err(format!(
                "samples[{i}] prop, attachment, player or generation differs from geometry"
            ));
        }
        if !s.coverage_complete || s.pose_tick != s.tick || s.obstacle_scan_tick != s.tick {
            return Err(format!("samples[{i}] requires complete coverage and matching pose_tick, obstacle_scan_tick and tick"));
        }
        if let Some(prev) = &previous {
            if prev.tick.checked_add(1) != Some(s.tick) {
                return Err(format!("samples[{i}] requires consecutive ticks"));
            }
        }
        let [a, b] = s.axis_world_m;
        let length = (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]);
        shortest = shortest.min(length);
        longest = longest.max(length);
        if !length.is_finite() || length <= 0.0 || longest - shortest > 0.0005 + 1e-12 {
            return Err(format!(
                "samples[{i}] invalid axis_world_m or axis length varied by more than 0.5 mm"
            ));
        }
        let mut minimum = f64::INFINITY;
        for ob in &boxes {
            let distance = capsule_obb_clearance_m(
                a,
                b,
                g.radius_m,
                ob.center_world,
                ob.half_extents,
                ob.rotation,
            )
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("samples[{i}] invalid geometry for obstacle {}", ob.id))?;
            // Match the sweep's strict zero threshold before any telemetry rounding.
            if distance <= 0.0 {
                return Err(format!(
                    "samples[{i}] touches or overlaps obstacle {}",
                    ob.id
                ));
            }
            minimum = minimum.min(distance);
            if let Some(prev) = &previous {
                match swept_capsule_obb_check(
                    prev.axis_world_m,
                    s.axis_world_m,
                    g.radius_m,
                    ob.center_world,
                    ob.half_extents,
                    ob.rotation,
                    0.0,
                ) {
                    Some(SweepCheck::Clear) => (),
                    Some(SweepCheck::AtOrBelow) => {
                        return Err(format!(
                            "sweep into samples[{i}] touches or overlaps obstacle {}",
                            ob.id
                        ))
                    }
                    Some(SweepCheck::Unknown) => {
                        return Err(format!(
                            "unresolved sweep into samples[{i}] for obstacle {}",
                            ob.id
                        ))
                    }
                    None => {
                        return Err(format!(
                            "invalid sweep into samples[{i}] for obstacle {}",
                            ob.id
                        ))
                    }
                }
            }
        }
        let mm = minimum * 1000.0;
        if !s.obstacle_clearance_mm.is_finite()
            || s.obstacle_clearance_mm < 0.0
            || (mm - s.obstacle_clearance_mm).abs() > super::ROUNDING
        {
            return Err(format!(
                "samples[{i}].obstacle_clearance_mm must be nonnegative and match replay ({mm} mm)"
            ));
        }
        previous = Some(s);
    }
    Ok(())
}
