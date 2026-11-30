//! Corridor contact solver: 5-DoF constrained sliding (2-DoF lateral centering,
//! 2-DoF angular cone alignment, 1-DoF bounded axial slide) plus multi-bone
//! chain spline conformance.

use backlot_bridge::{BonePoseOverride, TransformPod};
use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::ik::split_delta_by_yield;

/// Geometric definition of a cylindrical/curved contact corridor in its own
/// local frame (origin at entry `0`, inward axis `+Y`, radial plane `X/Z`).
/// Optional `waypoints_local` (`Corridor v2`) defines a multi-waypoint centerline spline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorridorGeometry {
    pub entry_radius_m: f32,
    pub min_depth_m: f32,
    pub max_depth_m: f32,
    pub curve_bend_deg: [f32; 2],
    pub max_cone_deg: f32,
    #[serde(default)]
    pub waypoints_local: Vec<[f32; 3]>,
}

impl CorridorGeometry {
    /// Sample `(center_local, unit_tangent_local)` along the corridor centerline at arc-length
    /// `depth_m` scaled by `scale`. Uses piecewise-linear arc-length interpolation across
    /// `waypoints_local` when `>= 2` waypoints are provided, otherwise falls back to straight `+Y`.
    pub fn sample_centerline(&self, depth_m: f32, scale: f32) -> (Vec3, Vec3) {
        if self.waypoints_local.len() < 2 {
            return (Vec3::new(0.0, depth_m, 0.0), Vec3::Y);
        }
        let pts: Vec<Vec3> = self
            .waypoints_local
            .iter()
            .map(|p| sanitize_vec3(Vec3::from_array(*p) * scale, Vec3::ZERO))
            .collect();
        if depth_m <= 0.0 {
            let tan = (pts[1] - pts[0]).try_normalize().unwrap_or(Vec3::Y);
            return (pts[0] + tan * depth_m, tan);
        }
        let mut accum = 0.0f32;
        for seg in pts.windows(2) {
            let delta = seg[1] - seg[0];
            let seg_len = delta.length();
            if seg_len <= 1e-6 {
                continue;
            }
            let tan = delta / seg_len;
            if accum + seg_len >= depth_m {
                let local_t = ((depth_m - accum) / seg_len).clamp(0.0, 1.0);
                return (seg[0].lerp(seg[1], local_t), tan);
            }
            accum += seg_len;
        }
        let last = pts[pts.len() - 1];
        let prev = pts[pts.len() - 2];
        let tan = (last - prev).try_normalize().unwrap_or(Vec3::Y);
        (last + tan * (depth_m - accum), tan)
    }

    /// Project `point_local` onto the closest arc-length position along `waypoints_local`,
    /// returning `(arc_depth_m, closest_center_local, unit_tangent_local)`.
    pub fn project_onto_centerline(&self, point_local: Vec3, scale: f32) -> (f32, Vec3, Vec3) {
        if self.waypoints_local.len() < 2 {
            let y = if point_local.y.is_finite() {
                point_local.y
            } else {
                0.0
            };
            return (y, Vec3::new(0.0, y, 0.0), Vec3::Y);
        }
        let pts: Vec<Vec3> = self
            .waypoints_local
            .iter()
            .map(|p| sanitize_vec3(Vec3::from_array(*p) * scale, Vec3::ZERO))
            .collect();
        let mut best_dist_sq = f32::INFINITY;
        let mut best = (0.0f32, pts[0], Vec3::Y);
        let mut accum = 0.0f32;
        for (idx, seg) in pts.windows(2).enumerate() {
            let delta = seg[1] - seg[0];
            let seg_len = delta.length();
            if seg_len <= 1e-6 {
                continue;
            }
            let tan = delta / seg_len;
            let raw_proj = (point_local - seg[0]).dot(tan);
            // Allow negative approach depth before the first segment and overshoot after the last.
            let proj = if (idx == 0 && raw_proj < 0.0)
                || (idx + 2 == pts.len() && raw_proj > seg_len)
            {
                raw_proj
            } else {
                raw_proj.clamp(0.0, seg_len)
            };
            let closest = seg[0] + tan * proj;
            let d2 = (point_local - closest).length_squared();
            if d2 < best_dist_sq {
                best_dist_sq = d2;
                best = (accum + proj, closest, tan);
            }
            accum += seg_len;
        }
        best
    }
}

/// Summary of an active corridor contact pair exposed to Lua (`host.get_active_contacts`) and IPC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveContactRecord {
    pub socket_id: String,
    pub telemetry: CorridorContactTelemetry,
}

/// Greedy closest-pair auto-binding between compatible probe and corridor sockets within `max_dist_m`.
/// Each slice entry is `(role_slot, socket_id, world_pos)`. Returns matched `(probe_idx, corridor_idx)` pairs.
pub fn auto_bind_compatible_sockets(
    probes: &[(&str, &str, Vec3)],
    corridors: &[(&str, &str, Vec3)],
    max_dist_m: f32,
) -> Vec<(usize, usize)> {
    let limit = if max_dist_m.is_finite() && max_dist_m > 0.0 {
        max_dist_m
    } else {
        0.35
    };
    let mut candidates: Vec<(f32, usize, usize)> = Vec::new();
    for (pi, (p_role, _, p_pos)) in probes.iter().enumerate() {
        for (ci, (c_role, _, c_pos)) in corridors.iter().enumerate() {
            if p_role == c_role {
                continue;
            }
            let dist = p_pos.distance(*c_pos);
            if dist.is_finite() && dist <= limit {
                candidates.push((dist, pi, ci));
            }
        }
    }
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut used_p = vec![false; probes.len()];
    let mut used_c = vec![false; corridors.len()];
    let mut out = Vec::new();
    for (_, pi, ci) in candidates {
        if !used_p[pi] && !used_c[ci] {
            used_p[pi] = true;
            used_c[ci] = true;
            out.push((pi, ci));
        }
    }
    out
}

/// Optional multi-bone chain attached to the probe for spline conformance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChainProbeGeometry {
    pub chain_bone_ids: Vec<u16>,
    pub segment_radii_m: Vec<f32>,
    pub max_bend_per_joint_deg: f32,
}

/// Frame-level contact diagnostics emitted by [`solve_corridor_contact`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorridorContactTelemetry {
    pub depth_m: f32,
    pub normalized_depth: f32,
    pub radial_offset_m: [f32; 2],
    pub radial_strain: f32,
    pub axial_velocity_mps: f32,
    pub entry_contact: bool,
}

/// Inputs to [`solve_corridor_contact`].
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorSolveInput {
    pub corridor_world: TransformPod,
    pub corridor: CorridorGeometry,
    pub probe_base_world: TransformPod,
    pub probe_tip_world: Vec3,
    pub probe_radius_m: f32,
    pub chain: Option<ChainProbeGeometry>,
    pub prev_depth_m: Option<f32>,
    pub dt: f32,
    pub probe_yield: f32,
    pub corridor_yield: f32,
}

/// Outputs from [`solve_corridor_contact`].
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorSolveOutput {
    pub probe_position_correction_world: Vec3,
    pub corridor_position_correction_world: Vec3,
    pub probe_target_rot_world: Quat,
    pub corridor_target_rot_world: Quat,
    pub clamped_depth_m: f32,
    pub chain_bone_overrides: Vec<BonePoseOverride>,
    pub telemetry: CorridorContactTelemetry,
}

fn sanitize_vec3(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

fn sanitize_non_neg(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.max(0.0)
    } else {
        fallback
    }
}

fn normalize_yield_weights(yield_a: f32, yield_b: f32) -> (f32, f32) {
    let ya = sanitize_non_neg(yield_a, 0.0);
    let yb = sanitize_non_neg(yield_b, 0.0);
    let sum = ya + yb;
    if !sum.is_finite() || sum <= 1e-8 {
        (0.5, 0.5)
    } else {
        (ya / sum, yb / sum)
    }
}

fn solve_cone_alignment(
    probe_axis_world: Vec3,
    corridor_inward_world: Vec3,
    probe_base_rot: Quat,
    corridor_rot: Quat,
    max_cone_deg: f32,
    probe_yield: f32,
    corridor_yield: f32,
) -> (Quat, Quat) {
    let max_cone_rad = sanitize_non_neg(max_cone_deg, 0.0).to_radians();
    let dot = probe_axis_world.dot(corridor_inward_world).clamp(-1.0, 1.0);
    let angle_rad = dot.acos();

    if !angle_rad.is_finite() || angle_rad <= max_cone_rad {
        return (probe_base_rot, corridor_rot);
    }

    let excess_rad = angle_rad - max_cone_rad;
    let cross = probe_axis_world.cross(corridor_inward_world);
    let axis = if cross.length_squared() > 1e-8 {
        cross.normalize()
    } else {
        let ortho = if corridor_inward_world.x.abs() < 0.9 {
            Vec3::X
        } else {
            Vec3::Z
        };
        corridor_inward_world
            .cross(ortho)
            .try_normalize()
            .unwrap_or(Vec3::Z)
    };

    let (wa, wb) = normalize_yield_weights(probe_yield, corridor_yield);
    let probe_rot_delta = Quat::from_axis_angle(axis, excess_rad * wa);
    let corridor_rot_delta = Quat::from_axis_angle(axis, -excess_rad * wb);

    (
        (probe_rot_delta * probe_base_rot).normalize(),
        (corridor_rot_delta * corridor_rot).normalize(),
    )
}

fn solve_chain_conformance(
    chain: Option<&ChainProbeGeometry>,
    curve_bend_deg: [f32; 2],
    depth_m: f32,
    clamped_depth_m: f32,
    entry_radius_m: f32,
) -> Vec<BonePoseOverride> {
    let Some(chain) = chain else {
        return Vec::new();
    };
    if chain.chain_bone_ids.is_empty() {
        return Vec::new();
    }

    let weight = if depth_m >= 0.0 && clamped_depth_m >= 0.0 {
        1.0
    } else {
        let approach_window = entry_radius_m.max(0.05);
        let t = (1.0 + depth_m / approach_window).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };

    let n = chain.chain_bone_ids.len() as f32;
    let bx = if curve_bend_deg[0].is_finite() {
        curve_bend_deg[0] / n
    } else {
        0.0
    };
    let bz = if curve_bend_deg[1].is_finite() {
        curve_bend_deg[1] / n
    } else {
        0.0
    };

    let mut per_joint_deg = Vec2::new(bx, bz);
    let max_bend = sanitize_non_neg(chain.max_bend_per_joint_deg, 0.0);
    let mag = per_joint_deg.length();
    if mag > max_bend && mag > 1e-6 {
        per_joint_deg *= max_bend / mag;
    }

    let rx = per_joint_deg.x.to_radians();
    let rz = per_joint_deg.y.to_radians();
    let angle_rad = (rx * rx + rz * rz).sqrt();
    let target_rot = if angle_rad > 1e-6 && angle_rad.is_finite() {
        let axis = Vec3::new(rx / angle_rad, 0.0, rz / angle_rad);
        Quat::from_axis_angle(axis, angle_rad)
    } else {
        Quat::IDENTITY
    };

    let attenuated_rot = Quat::IDENTITY.slerp(target_rot, weight);

    chain
        .chain_bone_ids
        .iter()
        .map(|&bone_id| BonePoseOverride {
            bone_id,
            local_translation: None,
            local_rotation: Some(attenuated_rot.to_array()),
            local_scale: None,
            weight,
        })
        .collect()
}

/// Solve 5-DoF constrained corridor contact and optional multi-bone chain conformance
/// with `parent_scale = 1.0`.
pub fn solve_corridor_contact(input: &CorridorSolveInput) -> CorridorSolveOutput {
    solve_corridor_contact_scaled(input, 1.0)
}

/// Solve 5-DoF constrained corridor contact and optional multi-bone chain conformance,
/// scaling `entry_radius_m`, `min_depth_m`, and `max_depth_m` by `parent_scale.clamp(0.25, 4.0)`.
pub fn solve_corridor_contact_scaled(
    input: &CorridorSolveInput,
    parent_scale: f32,
) -> CorridorSolveOutput {
    let scale = if parent_scale.is_finite() {
        parent_scale.clamp(0.25, 4.0)
    } else {
        1.0
    };

    let corridor_pos = sanitize_vec3(input.corridor_world.position_vec3(), Vec3::ZERO);
    let corridor_rot = input.corridor_world.rotation_quat();
    let probe_base_pos = sanitize_vec3(input.probe_base_world.position_vec3(), corridor_pos);
    let probe_base_rot = input.probe_base_world.rotation_quat();
    let probe_tip_pos = sanitize_vec3(input.probe_tip_world, probe_base_pos);

    // 1. Frame Projection into corridor local space (origin = entry, +Y = inward, X/Z = radial,
    //    or multi-waypoint spline centerline when `waypoints_local.len() >= 2`).
    let inv_corridor_rot = corridor_rot.inverse();
    let tip_local = inv_corridor_rot * (probe_tip_pos - corridor_pos);

    let (depth_m, center_local, tangent_local) = if input.corridor.waypoints_local.len() >= 2 {
        input.corridor.project_onto_centerline(tip_local, scale)
    } else {
        let y = if tip_local.y.is_finite() { tip_local.y } else { 0.0 };
        (y, Vec3::new(0.0, y, 0.0), Vec3::Y)
    };
    let radial_vec_local = sanitize_vec3(tip_local - center_local, Vec3::ZERO);
    let dx = if radial_vec_local.x.is_finite() {
        radial_vec_local.x
    } else {
        0.0
    };
    let dz = if radial_vec_local.z.is_finite() {
        radial_vec_local.z
    } else {
        0.0
    };

    // 2. Lateral Centering (2 DoF) & 4. Bounded Axial Slide (1 DoF).
    let entry_radius = if input.corridor.entry_radius_m.is_finite() {
        (input.corridor.entry_radius_m * scale).max(1e-4)
    } else {
        1e-4
    };
    let probe_radius = sanitize_non_neg(input.probe_radius_m, 0.0);
    let radial_strain = probe_radius / entry_radius;

    let min_depth = if input.corridor.min_depth_m.is_finite() {
        input.corridor.min_depth_m * scale
    } else {
        0.0
    };
    let max_depth = if input.corridor.max_depth_m.is_finite() {
        (input.corridor.max_depth_m * scale).max(min_depth)
    } else {
        min_depth
    };
    let clamped_depth_m = depth_m.clamp(min_depth, max_depth);
    let (clamped_center_local, clamped_tangent_local) = if input.corridor.waypoints_local.len() >= 2
    {
        input.corridor.sample_centerline(clamped_depth_m, scale)
    } else {
        (Vec3::new(0.0, clamped_depth_m, 0.0), tangent_local)
    };
    let total_corr_local = sanitize_vec3(clamped_center_local - tip_local, Vec3::ZERO);

    let total_corr_world = corridor_rot * total_corr_local;
    let (probe_position_correction_world, corridor_delta_to_probe) =
        split_delta_by_yield(total_corr_world, input.probe_yield, input.corridor_yield);
    let corridor_position_correction_world = -corridor_delta_to_probe;

    // 3. Angular Cone Alignment (2 DoF) against local spline tangent (or straight +Y).
    let corridor_inward_world = (corridor_rot * clamped_tangent_local)
        .try_normalize()
        .unwrap_or(corridor_rot * Vec3::Y);
    let probe_axis_world = (probe_tip_pos - probe_base_pos)
        .try_normalize()
        .unwrap_or(corridor_inward_world);
    let (probe_target_rot_world, corridor_target_rot_world) = solve_cone_alignment(
        probe_axis_world,
        corridor_inward_world,
        probe_base_rot,
        corridor_rot,
        input.corridor.max_cone_deg,
        input.probe_yield,
        input.corridor_yield,
    );

    // 5. Multi-Bone Chain Conformance.
    let chain_bone_overrides = solve_chain_conformance(
        input.chain.as_ref(),
        input.corridor.curve_bend_deg,
        depth_m,
        clamped_depth_m,
        entry_radius,
    );

    // 6. Telemetry.
    let axial_velocity_mps = match input.prev_depth_m {
        Some(prev) if prev.is_finite() && input.dt.is_finite() && input.dt > 1e-6 => {
            (depth_m - prev) / input.dt
        }
        _ => 0.0,
    };
    let normalized_depth = (clamped_depth_m / max_depth.max(1e-4)).clamp(0.0, 1.0);
    let entry_contact = depth_m >= 0.0;

    CorridorSolveOutput {
        probe_position_correction_world,
        corridor_position_correction_world,
        probe_target_rot_world,
        corridor_target_rot_world,
        clamped_depth_m,
        chain_bone_overrides,
        telemetry: CorridorContactTelemetry {
            depth_m,
            normalized_depth,
            radial_offset_m: [dx, dz],
            radial_strain,
            axial_velocity_mps,
            entry_contact,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_corridor() -> CorridorGeometry {
        CorridorGeometry {
            entry_radius_m: 0.04,
            min_depth_m: 0.0,
            max_depth_m: 0.20,
            curve_bend_deg: [0.0, 0.0],
            max_cone_deg: 25.0,
            waypoints_local: Vec::new(),
        }
    }

    fn base_input() -> CorridorSolveInput {
        CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: default_corridor(),
            probe_base_world: TransformPod::from_glam(Vec3::new(0.0, -0.20, 0.0), Quat::IDENTITY),
            probe_tip_world: Vec3::new(0.0, 0.05, 0.0),
            probe_radius_m: 0.02,
            chain: None,
            prev_depth_m: None,
            dt: 1.0 / 60.0,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        }
    }

    #[test]
    fn approaching_before_entry_reports_no_contact_and_zero_normalized_depth() {
        let mut input = base_input();
        input.corridor.min_depth_m = -0.50;
        input.probe_tip_world = Vec3::new(0.0, -0.10, 0.0);

        let out = solve_corridor_contact(&input);
        assert!(!out.telemetry.entry_contact);
        assert!((out.telemetry.depth_m + 0.10).abs() < 1e-6);
        assert_eq!(out.telemetry.normalized_depth, 0.0);
        assert!((out.telemetry.radial_strain - 0.5).abs() < 1e-6);
    }

    #[test]
    fn engaged_sliding_within_bounds_produces_zero_axial_pushback() {
        let mut input = base_input();
        input.probe_tip_world = Vec3::new(0.0, 0.10, 0.0);

        let out = solve_corridor_contact(&input);
        assert!(out.telemetry.entry_contact);
        assert!((out.clamped_depth_m - 0.10).abs() < 1e-6);
        assert!((out.telemetry.normalized_depth - 0.5).abs() < 1e-6);
        assert!(out.probe_position_correction_world.y.abs() < 1e-6);
        assert!(out.corridor_position_correction_world.y.abs() < 1e-6);
    }

    #[test]
    fn depth_clamping_at_min_and_max_emits_axial_pushback() {
        // Below min_depth_m
        let mut input_min = base_input();
        input_min.corridor.min_depth_m = 0.02;
        input_min.probe_tip_world = Vec3::new(0.0, -0.03, 0.0);
        let out_min = solve_corridor_contact(&input_min);
        assert!((out_min.clamped_depth_m - 0.02).abs() < 1e-6);
        assert!((out_min.probe_position_correction_world.y - 0.05).abs() < 1e-6);

        // Above max_depth_m
        let mut input_max = base_input();
        input_max.probe_tip_world = Vec3::new(0.0, 0.30, 0.0);
        let out_max = solve_corridor_contact(&input_max);
        assert!((out_max.clamped_depth_m - 0.20).abs() < 1e-6);
        assert!((out_max.probe_position_correction_world.y + 0.10).abs() < 1e-6);
        assert!((out_max.telemetry.normalized_depth - 1.0).abs() < 1e-6);
    }

    #[test]
    fn radial_centering_across_height_mismatch_splits_via_yield_weights() {
        // Simulate 5'0" vs 6'5" vertical (Z) and lateral (X) offset.
        let mut input = base_input();
        input.probe_tip_world = Vec3::new(0.08, 0.10, 0.40);
        input.probe_yield = 0.25;
        input.corridor_yield = 0.75;

        let out = solve_corridor_contact(&input);
        assert!((out.telemetry.radial_offset_m[0] - 0.08).abs() < 1e-6);
        assert!((out.telemetry.radial_offset_m[1] - 0.40).abs() < 1e-6);

        // Probe receives 25% of (-0.08, 0, -0.40) -> (-0.02, 0, -0.10).
        assert!((out.probe_position_correction_world.x + 0.02).abs() < 1e-6);
        assert!((out.probe_position_correction_world.z + 0.10).abs() < 1e-6);

        // Corridor receives 75% in the opposite direction -> (+0.06, 0, +0.30).
        assert!((out.corridor_position_correction_world.x - 0.06).abs() < 1e-6);
        assert!((out.corridor_position_correction_world.z - 0.30).abs() < 1e-6);

        // Net gap closes to zero.
        let net_dx = input.probe_tip_world.x + out.probe_position_correction_world.x
            - (input.corridor_world.position[0] + out.corridor_position_correction_world.x);
        let net_dz = input.probe_tip_world.z + out.probe_position_correction_world.z
            - (input.corridor_world.position[2] + out.corridor_position_correction_world.z);
        assert!(net_dx.abs() < 1e-6);
        assert!(net_dz.abs() < 1e-6);
    }

    #[test]
    fn angular_cone_clamping_and_chain_spline_conformance() {
        let mut input = base_input();
        input.corridor.max_cone_deg = 15.0;
        input.corridor.curve_bend_deg = [30.0, 0.0];
        input.probe_yield = 0.5;
        input.corridor_yield = 0.5;
        // 45 deg tilt from +Y toward +X
        input.probe_base_world = TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY);
        input.probe_tip_world = Vec3::new(0.10, 0.10, 0.0);
        input.chain = Some(ChainProbeGeometry {
            chain_bone_ids: vec![10, 11, 12],
            segment_radii_m: vec![0.02, 0.018, 0.015],
            max_bend_per_joint_deg: 6.0,
        });

        let out = solve_corridor_contact(&input);

        // After splitting 30 deg excess (45 - 15) equally, angle between rotated probe
        // axis and rotated corridor +Y should be clamped to 15 deg.
        let probe_delta = out.probe_target_rot_world * input.probe_base_world.rotation_quat().inverse();
        let new_probe_axis = probe_delta * (input.probe_tip_world - Vec3::ZERO).normalize();
        let new_corridor_inward = out.corridor_target_rot_world * Vec3::Y;
        let final_angle_deg = new_probe_axis.dot(new_corridor_inward).clamp(-1.0, 1.0).acos().to_degrees();
        assert!((final_angle_deg - 15.0).abs() < 1e-3);

        // Chain has 3 joints; requested 30 / 3 = 10 deg/joint, clamped to 6 deg/joint.
        assert_eq!(out.chain_bone_overrides.len(), 3);
        for ov in &out.chain_bone_overrides {
            assert_eq!(ov.local_translation, None);
            assert!((ov.weight - 1.0).abs() < 1e-6);
            let q = Quat::from_array(ov.local_rotation.expect("rotation present"));
            let (_axis, angle_rad) = q.to_axis_angle();
            assert!((angle_rad.to_degrees() - 6.0).abs() < 1e-3);
        }

        // Far negative depth attenuates chain weight to 0.0 (identity).
        let mut far_input = input.clone();
        far_input.probe_tip_world = Vec3::new(0.0, -0.50, 0.0);
        let far_out = solve_corridor_contact(&far_input);
        assert_eq!(far_out.chain_bone_overrides.len(), 3);
        for ov in &far_out.chain_bone_overrides {
            assert_eq!(ov.weight, 0.0);
            let q = Quat::from_array(ov.local_rotation.expect("rotation present"));
            assert!(q.angle_between(Quat::IDENTITY) < 1e-5);
        }
    }

    #[test]
    fn axial_velocity_sign_and_magnitude() {
        let mut input = base_input();
        input.dt = 0.05;
        input.prev_depth_m = Some(0.05);
        input.probe_tip_world = Vec3::new(0.0, 0.15, 0.0);

        let out_inward = solve_corridor_contact(&input);
        assert!((out_inward.telemetry.axial_velocity_mps - 2.0).abs() < 1e-5);

        input.prev_depth_m = Some(0.20);
        let out_outward = solve_corridor_contact(&input);
        assert!((out_outward.telemetry.axial_velocity_mps + 1.0).abs() < 1e-5);
    }

    #[test]
    fn scale_aware_corridor_clamps_and_scales_bounds() {
        let mut input = base_input();
        input.probe_tip_world = Vec3::new(0.0, 0.30, 0.0);
        input.probe_radius_m = 0.04;

        // 2x parent scale doubles max_depth (0.20 -> 0.40) and entry_radius (0.04 -> 0.08).
        let out_2x = solve_corridor_contact_scaled(&input, 2.0);
        assert!((out_2x.clamped_depth_m - 0.30).abs() < 1e-5);
        assert!((out_2x.telemetry.radial_strain - 0.5).abs() < 1e-5);

        // Extreme scales clamp to [0.25, 4.0].
        let out_tiny = solve_corridor_contact_scaled(&input, 0.01);
        // 0.25 * 0.20 = 0.05 max_depth
        assert!((out_tiny.clamped_depth_m - 0.05).abs() < 1e-5);

        let mut deep_input = base_input();
        deep_input.probe_tip_world = Vec3::new(0.0, 1.5, 0.0);
        let out_huge = solve_corridor_contact_scaled(&deep_input, 100.0);
        // 4.0 * 0.20 = 0.80 max_depth
        assert!((out_huge.clamped_depth_m - 0.80).abs() < 1e-5);
    }

    #[test]
    fn nan_and_zero_length_probe_guards_are_finite() {
        let mut input = base_input();
        // Zero-length probe (base == tip) and NaN scale/dt/radii.
        input.probe_base_world = TransformPod::IDENTITY;
        input.probe_tip_world = Vec3::ZERO;
        input.probe_radius_m = f32::NAN;
        input.dt = 0.0;
        input.prev_depth_m = Some(f32::INFINITY);
        input.corridor.entry_radius_m = f32::NAN;
        input.corridor.max_cone_deg = f32::NAN;

        let out = solve_corridor_contact_scaled(&input, f32::NAN);
        assert!(out.probe_position_correction_world.is_finite());
        assert!(out.corridor_position_correction_world.is_finite());
        assert!(out.probe_target_rot_world.is_finite());
        assert!(out.corridor_target_rot_world.is_finite());
        assert!(out.clamped_depth_m.is_finite());
        assert!(out.telemetry.radial_strain.is_finite());
        assert!(out.telemetry.axial_velocity_mps.is_finite());
    }

    #[test]
    fn corridor_v2_waypoint_spline_and_auto_bind() {
        let mut input = base_input();
        input.corridor.waypoints_local = vec![
            [0.0, 0.0, 0.0],
            [0.0, 0.10, 0.02],
            [0.0, 0.20, 0.08],
        ];
        input.probe_tip_world = Vec3::new(0.02, 0.10, 0.05);
        let out = solve_corridor_contact(&input);
        assert!(out.telemetry.entry_contact);
        assert!(out.clamped_depth_m > 0.05);
        assert!(out.probe_position_correction_world.is_finite());

        let probes = vec![
            ("role_a", "probe_1", Vec3::new(0.0, 0.0, 0.9)),
            ("role_a", "probe_2", Vec3::new(2.0, 0.0, 0.9)),
        ];
        let corridors = vec![
            ("role_b", "corr_1", Vec3::new(0.0, 0.08, 0.9)),
            ("role_a", "corr_same_role", Vec3::new(0.0, 0.01, 0.9)),
        ];
        let pairs = auto_bind_compatible_sockets(&probes, &corridors, 0.25);
        assert_eq!(pairs, vec![(0, 0)]);
    }
}
