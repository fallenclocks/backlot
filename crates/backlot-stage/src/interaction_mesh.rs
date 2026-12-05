//! Interaction-mesh retargeting & RANSAC geometry-first 3D surface fitting (Epic #23 Tier 1A).
//!
//! Solves pose adaptation on uneven terrain, mismatched actor proportions (`0.85x–1.15x`), and
//! arbitrary world props (`4 cm` pipes, `70 cm` trees, walls, benches) using:
//! - Hard bone-length XPBD distance constraints (never stretching character limbs),
//! - Positive tetrahedral volume barriers (`TetVolumeCell`, preventing sliver-tet limb crossing on thin pipes),
//! - Unilateral plane/cylinder obstacle keep-out barriers, and
//! - Deterministic RANSAC / normal-cluster geometry classification (`Plane`, `Cylinder`, `BoxCorner`).

use glam::Vec3;

const EPS: f32 = 1e-6;

/// Single node in a sparse anatomical + environmental tetrahedral interaction mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InteractionNode {
    /// Semantic / canonical bone ID (or synthetic env landmark ID).
    pub id: u16,
    /// Authored reference position (canonical meters).
    pub rest_pos: Vec3,
    /// Target / desired animation or live world-pin position.
    pub target_pos: Vec3,
    /// Inverse mass (`0.0` = hard-pinned anchor such as tree/pipe grab target or planted foot).
    pub inv_mass: f32,
    /// Anatomical capsule clearance radius around this node (`m`).
    pub limb_radius_m: f32,
}

impl Default for InteractionNode {
    fn default() -> Self {
        Self {
            id: 0,
            rest_pos: Vec3::ZERO,
            target_pos: Vec3::ZERO,
            inv_mass: 1.0,
            limb_radius_m: 0.04,
        }
    }
}

/// Hard anatomical bone-length constraint preserving rigid segment lengths on any rig scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneLengthConstraint {
    pub a: usize,
    pub b: usize,
    pub rest_len_m: f32,
}

/// Soft spatial edge encoding authored relational structure (hand-to-hand, hand-to-pelvis, hand-to-prop).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InteractionEdge {
    pub a: usize,
    pub b: usize,
    /// Expected spatial vector `pos[b] - pos[a]` in world/canonical frame.
    pub rest_delta: Vec3,
    /// Relative stiffness weight (`0.0..=1.0`).
    pub weight: f32,
    /// If `true`, pulls vector difference `(p_b - p_a) -> rest_delta`; if `false`, preserves scalar distance.
    pub preserve_direction: bool,
}

/// Oriented tetrahedron whose signed volume must remain strictly above `min_volume_ratio * |rest_signed_volume|`
/// so limbs never invert through thin props (`4 cm` pipes) or swap chirality.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TetVolumeCell {
    pub indices: [usize; 4],
    pub rest_signed_volume: f32,
    pub min_volume_ratio: f32,
}

impl TetVolumeCell {
    /// Construct a [`TetVolumeCell`] computing `rest_signed_volume` from reference positions.
    pub fn from_rest_positions(indices: [usize; 4], rest_positions: &[Vec3], min_volume_ratio: f32) -> Option<Self> {
        let p0 = *rest_positions.get(indices[0])?;
        let p1 = *rest_positions.get(indices[1])?;
        let p2 = *rest_positions.get(indices[2])?;
        let p3 = *rest_positions.get(indices[3])?;
        let vol = signed_tet_volume(p0, p1, p2, p3);
        if !vol.is_finite() || vol.abs() <= 1e-8 {
            return None;
        }
        Some(Self {
            indices,
            rest_signed_volume: vol,
            min_volume_ratio: if min_volume_ratio.is_finite() {
                min_volume_ratio.clamp(0.02, 0.95)
            } else {
                0.15
            },
        })
    }
}

/// Unilateral environmental keep-out barrier for free / weakly constrained nodes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SurfaceObstacleBarrier {
    Plane {
        origin: Vec3,
        normal: Vec3,
    },
    Cylinder {
        axis_origin: Vec3,
        axis_dir: Vec3,
        radius_m: f32,
        half_height_m: f32,
    },
}

/// Complete interaction mesh problem definition (reuse or construct without inner-loop allocations).
#[derive(Debug, Clone, Default)]
pub struct InteractionMeshSpec {
    pub nodes: Vec<InteractionNode>,
    pub bones: Vec<BoneLengthConstraint>,
    pub edges: Vec<InteractionEdge>,
    pub tets: Vec<TetVolumeCell>,
    pub obstacles: Vec<SurfaceObstacleBarrier>,
}

/// Solver parameters for [`solve_interaction_mesh`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InteractionMeshSolverConfig {
    pub iterations: usize,
    pub edge_stiffness: f32,
    pub target_pull_stiffness: f32,
    pub volume_stiffness: f32,
}

impl Default for InteractionMeshSolverConfig {
    fn default() -> Self {
        Self {
            iterations: 20,
            edge_stiffness: 0.35,
            target_pull_stiffness: 0.45,
            volume_stiffness: 0.85,
        }
    }
}

/// Output positions and invariant telemetry returned by [`solve_interaction_mesh`].
#[derive(Debug, Clone, PartialEq)]
pub struct InteractionMeshSolveResult {
    pub positions: Vec<Vec3>,
    pub max_bone_length_error_m: f32,
    pub inverted_tet_count: usize,
    pub max_surface_penetration_m: f32,
    pub iterations_run: usize,
}

#[inline]
pub fn signed_tet_volume(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3) -> f32 {
    (p1 - p0).dot((p2 - p0).cross(p3 - p0)) / 6.0
}

#[inline]
fn sanitize_vec3(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

#[inline]
fn project_node_out_of_obstacle(pos: &mut Vec3, radius_m: f32, obs: SurfaceObstacleBarrier) {
    let clearance = if radius_m.is_finite() {
        radius_m.clamp(0.0, 0.35)
    } else {
        0.04
    };
    match obs {
        SurfaceObstacleBarrier::Plane { origin, normal } => {
            if !origin.is_finite() || !normal.is_finite() {
                return;
            }
            let Some(n) = normal.try_normalize() else {
                return;
            };
            let dist = (*pos - origin).dot(n);
            if dist < clearance {
                *pos += n * (clearance - dist);
            }
        }
        SurfaceObstacleBarrier::Cylinder {
            axis_origin,
            axis_dir,
            radius_m: cyl_r,
            half_height_m,
        } => {
            if !axis_origin.is_finite()
                || !axis_dir.is_finite()
                || !cyl_r.is_finite()
                || !half_height_m.is_finite()
            {
                return;
            }
            let Some(dir) = axis_dir.try_normalize() else {
                return;
            };
            let rel = *pos - axis_origin;
            let axial = rel.dot(dir);
            if axial.abs() > half_height_m.max(0.05) + clearance {
                return;
            }
            let radial_vec = rel - dir * axial;
            let r_dist = radial_vec.length();
            let min_r = cyl_r.max(0.0) + clearance;
            if r_dist < min_r {
                let out_dir = radial_vec
                    .try_normalize()
                    .unwrap_or_else(|| {
                        let ortho = if dir.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
                        dir.cross(ortho).normalize_or(Vec3::X)
                    });
                *pos = axis_origin + dir * axial + out_dir * min_r;
            }
        }
    }
}

#[inline]
fn measure_obstacle_penetration(pos: Vec3, radius_m: f32, obs: SurfaceObstacleBarrier) -> f32 {
    let clearance = if radius_m.is_finite() {
        radius_m.clamp(0.0, 0.35)
    } else {
        0.04
    };
    match obs {
        SurfaceObstacleBarrier::Plane { origin, normal } => {
            if let Some(n) = normal.is_finite().then_some(normal).and_then(|v| v.try_normalize()) {
                if origin.is_finite() {
                    return (clearance - (pos - origin).dot(n)).max(0.0);
                }
            }
            0.0
        }
        SurfaceObstacleBarrier::Cylinder {
            axis_origin,
            axis_dir,
            radius_m: cyl_r,
            half_height_m,
        } => {
            if let Some(dir) = axis_dir.is_finite().then_some(axis_dir).and_then(|v| v.try_normalize()) {
                if axis_origin.is_finite() && cyl_r.is_finite() && half_height_m.is_finite() {
                    let rel = pos - axis_origin;
                    let axial = rel.dot(dir);
                    if axial.abs() <= half_height_m.max(0.05) {
                        let r_dist = (rel - dir * axial).length();
                        return (cyl_r.max(0.0) + clearance - r_dist).max(0.0);
                    }
                }
            }
            0.0
        }
    }
}

/// Solve a bone-length-constrained + positive-tet-volume XPBD interaction mesh.
pub fn solve_interaction_mesh(
    spec: &InteractionMeshSpec,
    config: &InteractionMeshSolverConfig,
) -> InteractionMeshSolveResult {
    let n = spec.nodes.len();
    if n == 0 {
        return InteractionMeshSolveResult {
            positions: Vec::new(),
            max_bone_length_error_m: 0.0,
            inverted_tet_count: 0,
            max_surface_penetration_m: 0.0,
            iterations_run: 0,
        };
    }

    let iters = config.iterations.clamp(1, 128);
    let edge_k = if config.edge_stiffness.is_finite() {
        config.edge_stiffness.clamp(0.0, 1.0)
    } else {
        0.35
    };
    let pull_k = if config.target_pull_stiffness.is_finite() {
        config.target_pull_stiffness.clamp(0.0, 1.0)
    } else {
        0.45
    };
    let vol_k = if config.volume_stiffness.is_finite() {
        config.volume_stiffness.clamp(0.0, 1.0)
    } else {
        0.85
    };

    let mut pos: Vec<Vec3> = spec
        .nodes
        .iter()
        .map(|node| {
            let rp = sanitize_vec3(node.rest_pos, Vec3::ZERO);
            sanitize_vec3(node.target_pos, rp)
        })
        .collect();

    let targets: Vec<Vec3> = spec
        .nodes
        .iter()
        .map(|node| {
            let rp = sanitize_vec3(node.rest_pos, Vec3::ZERO);
            sanitize_vec3(node.target_pos, rp)
        })
        .collect();

    let inv_mass: Vec<f32> = spec
        .nodes
        .iter()
        .map(|node| {
            if node.inv_mass.is_finite() && node.inv_mass > 0.0 {
                node.inv_mass
            } else {
                0.0
            }
        })
        .collect();

    for _ in 0..iters {
        // 1. Soft spatial relational edges preserving hand-to-body / hand-to-prop topology.
        if edge_k > 1e-5 {
            for edge in &spec.edges {
                if edge.a >= n || edge.b >= n || edge.a == edge.b || !edge.rest_delta.is_finite() {
                    continue;
                }
                let wa = inv_mass[edge.a];
                let wb = inv_mass[edge.b];
                let w_sum = wa + wb;
                if w_sum <= EPS {
                    continue;
                }
                let ew = if edge.weight.is_finite() {
                    edge.weight.clamp(0.0, 1.0) * edge_k
                } else {
                    0.0
                };
                if ew <= 1e-5 {
                    continue;
                }
                let cur_delta = pos[edge.b] - pos[edge.a];
                let corr = if edge.preserve_direction {
                    (edge.rest_delta - cur_delta) * ew
                } else {
                    let rest_len = edge.rest_delta.length();
                    let cur_len = cur_delta.length();
                    if cur_len > EPS {
                        cur_delta * ((rest_len - cur_len) / cur_len) * ew
                    } else {
                        Vec3::ZERO
                    }
                };
                if corr.is_finite() {
                    pos[edge.a] -= corr * (wa / w_sum);
                    pos[edge.b] += corr * (wb / w_sum);
                }
            }
        }

        // 2. Weak target attraction on unpinned nodes.
        if pull_k > 1e-5 {
            for i in 0..n {
                if inv_mass[i] > 0.0 {
                    pos[i] = pos[i].lerp(targets[i], pull_k * 0.25);
                } else {
                    pos[i] = targets[i];
                }
            }
        }

        // 3. Positive-volume tetrahedral barriers (no sliver-tet inversion on thin pipes).
        if vol_k > 1e-5 {
            for tet in &spec.tets {
                let [i0, i1, i2, i3] = tet.indices;
                if i0 >= n
                    || i1 >= n
                    || i2 >= n
                    || i3 >= n
                    || i0 == i1
                    || i0 == i2
                    || i0 == i3
                    || i1 == i2
                    || i1 == i3
                    || i2 == i3
                    || !tet.rest_signed_volume.is_finite()
                    || tet.rest_signed_volume.abs() <= 1e-8
                {
                    continue;
                }
                let sign = tet.rest_signed_volume.signum();
                let min_six_v = 6.0
                    * tet.rest_signed_volume.abs()
                    * tet.min_volume_ratio.clamp(0.02, 0.95);
                let p0 = pos[i0];
                let p1 = pos[i1];
                let p2 = pos[i2];
                let p3 = pos[i3];
                let cur_six_v = (p1 - p0).dot((p2 - p0).cross(p3 - p0));
                let signed_cur = sign * cur_six_v;
                if signed_cur < min_six_v {
                    let g1 = (p2 - p0).cross(p3 - p0);
                    let g2 = (p3 - p0).cross(p1 - p0);
                    let g3 = (p1 - p0).cross(p2 - p0);
                    let g0 = -(g1 + g2 + g3);
                    let denom = inv_mass[i0] * g0.length_squared()
                        + inv_mass[i1] * g1.length_squared()
                        + inv_mass[i2] * g2.length_squared()
                        + inv_mass[i3] * g3.length_squared();
                    if denom.is_finite() && denom > 1e-10 {
                        let lambda = ((min_six_v - signed_cur) / denom) * vol_k;
                        let s_lam = sign * lambda;
                        if s_lam.is_finite() {
                            pos[i0] += g0 * (inv_mass[i0] * s_lam);
                            pos[i1] += g1 * (inv_mass[i1] * s_lam);
                            pos[i2] += g2 * (inv_mass[i2] * s_lam);
                            pos[i3] += g3 * (inv_mass[i3] * s_lam);
                        }
                    }
                }
            }
        }

        // 4. Hard bone-length distance projection (compliance = 0.0).
        for bone in &spec.bones {
            if bone.a >= n
                || bone.b >= n
                || bone.a == bone.b
                || !bone.rest_len_m.is_finite()
                || bone.rest_len_m <= 1e-5
            {
                continue;
            }
            let wa = inv_mass[bone.a];
            let wb = inv_mass[bone.b];
            let w_sum = wa + wb;
            if w_sum <= EPS {
                continue;
            }
            let diff = pos[bone.b] - pos[bone.a];
            let cur_len = diff.length();
            if cur_len > EPS {
                let err = (cur_len - bone.rest_len_m) / cur_len;
                let corr = diff * err;
                pos[bone.a] += corr * (wa / w_sum);
                pos[bone.b] -= corr * (wb / w_sum);
            }
        }

        // 5. Unilateral surface keep-out barriers + re-pin `inv_mass == 0.0` anchors.
        for i in 0..n {
            if inv_mass[i] <= 0.0 {
                pos[i] = targets[i];
                continue;
            }
            let r = spec.nodes[i].limb_radius_m;
            for &obs in &spec.obstacles {
                project_node_out_of_obstacle(&mut pos[i], r, obs);
            }
            if !pos[i].is_finite() {
                pos[i] = sanitize_vec3(spec.nodes[i].rest_pos, Vec3::ZERO);
            }
        }
    }

    // Final rigid bone-length cleanup pass so reported bone stretch stays sub-millimeter
    // while keeping pinned nodes exact.
    for _ in 0..12 {
        for bone in &spec.bones {
            if bone.a >= n
                || bone.b >= n
                || bone.a == bone.b
                || !bone.rest_len_m.is_finite()
                || bone.rest_len_m <= 1e-5
            {
                continue;
            }
            let wa = inv_mass[bone.a];
            let wb = inv_mass[bone.b];
            let w_sum = wa + wb;
            if w_sum <= EPS {
                continue;
            }
            let diff = pos[bone.b] - pos[bone.a];
            let cur_len = diff.length();
            if cur_len > EPS {
                let corr = diff * ((cur_len - bone.rest_len_m) / cur_len);
                pos[bone.a] += corr * (wa / w_sum);
                pos[bone.b] -= corr * (wb / w_sum);
            }
        }
        for i in 0..n {
            if inv_mass[i] <= 0.0 {
                pos[i] = targets[i];
            } else {
                let r = spec.nodes[i].limb_radius_m;
                for &obs in &spec.obstacles {
                    project_node_out_of_obstacle(&mut pos[i], r, obs);
                }
            }
        }
    }

    let mut max_bone_err = 0.0_f32;
    for bone in &spec.bones {
        if bone.a < n && bone.b < n && bone.rest_len_m.is_finite() {
            let err = ((pos[bone.b] - pos[bone.a]).length() - bone.rest_len_m).abs();
            if err.is_finite() {
                max_bone_err = max_bone_err.max(err);
            }
        }
    }

    let mut inverted_tet_count = 0usize;
    for tet in &spec.tets {
        let [i0, i1, i2, i3] = tet.indices;
        if i0 < n && i1 < n && i2 < n && i3 < n && tet.rest_signed_volume.abs() > 1e-8 {
            let v = signed_tet_volume(pos[i0], pos[i1], pos[i2], pos[i3]);
            if v * tet.rest_signed_volume.signum() <= 0.0 {
                inverted_tet_count += 1;
            }
        }
    }

    let mut max_surface_pen_m = 0.0_f32;
    for i in 0..n {
        if inv_mass[i] > 0.0 {
            for &obs in &spec.obstacles {
                let pen = measure_obstacle_penetration(pos[i], spec.nodes[i].limb_radius_m, obs);
                if pen.is_finite() {
                    max_surface_pen_m = max_surface_pen_m.max(pen);
                }
            }
        }
    }

    InteractionMeshSolveResult {
        positions: pos,
        max_bone_length_error_m: max_bone_err,
        inverted_tet_count,
        max_surface_penetration_m: max_surface_pen_m,
        iterations_run: iters,
    }
}

/// 3D world raycast/swept-sphere surface hit sample for geometry-first RANSAC classification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceProbeSample {
    pub position: [f32; 3],
    pub normal: [f32; 3],
}

/// Classified primitive fitted from raw 3D probe points + surface normals.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FittedSurfacePrimitive {
    Plane {
        origin: [f32; 3],
        normal: [f32; 3],
        inlier_count: usize,
        rms_error_m: f32,
    },
    Cylinder {
        axis_origin: [f32; 3],
        axis_dir: [f32; 3],
        radius_m: f32,
        inlier_count: usize,
        rms_error_m: f32,
    },
    BoxCorner {
        corner_point: [f32; 3],
        normal_a: [f32; 3],
        normal_b: [f32; 3],
        inlier_count: usize,
    },
    None,
}

fn solve_2d_normal_ray_center(p0: Vec3, n0: Vec3, p1: Vec3, n1: Vec3, axis: Vec3) -> Option<(Vec3, f32)> {
    let u = if axis.z.abs() < 0.9 {
        axis.cross(Vec3::Z).normalize_or(Vec3::X)
    } else {
        axis.cross(Vec3::X).normalize_or(Vec3::Y)
    };
    let v = axis.cross(u).normalize();

    let n0p = (n0 - axis * n0.dot(axis)).try_normalize()?;
    let n1p = (n1 - axis * n1.dot(axis)).try_normalize()?;
    let p0p = p0 - axis * p0.dot(axis);
    let p1p = p1 - axis * p1.dot(axis);

    let a0 = Vec3::new(p0p.dot(u), p0p.dot(v), 0.0);
    let d0 = Vec3::new(n0p.dot(u), n0p.dot(v), 0.0);
    let a1 = Vec3::new(p1p.dot(u), p1p.dot(v), 0.0);
    let d1 = Vec3::new(n1p.dot(u), n1p.dot(v), 0.0);

    // Intersect lines `a0 - t0 * d0 = a1 - t1 * d1` (`(-d0)*t0 + d1*t1 = a1 - a0`) in perp plane.
    let det = -d0.x * d1.y + d0.y * d1.x;
    if det.abs() < 1e-4 {
        return None;
    }
    let rhs_x = a1.x - a0.x;
    let rhs_y = a1.y - a0.y;
    let t0 = (rhs_x * d1.y - rhs_y * d1.x) / det;
    let t1 = (-d0.x * rhs_y + d0.y * rhs_x) / det;
    if !t0.is_finite() || !t1.is_finite() || t0 < 0.012 || t1 < 0.012 || t0 > 2.0 || t1 > 2.0 {
        return None;
    }
    let r = 0.5 * (t0 + t1);
    if (t0 - t1).abs() > (0.015 + 0.15 * r) {
        return None;
    }
    let center_2d = a0 - d0 * t0;
    let center_perp = u * center_2d.x + v * center_2d.y;
    Some((center_perp, r))
}

/// Deterministic RANSAC / normal-cluster surface primitive classifier over world probe hits.
///
/// Accurately distinguishes:
/// - **Flat walls / panels (`Plane`)**,
/// - **`90°` box / pillar corners (`BoxCorner`)** — explicitly rejecting corner-to-cylinder false positives,
/// - **Round pipes (`>= 3 cm` diameter) through large trees (`<= 3 m` diameter) (`Cylinder`)**.
pub fn fit_surface_primitive_ransac(samples: &[SurfaceProbeSample]) -> FittedSurfacePrimitive {
    let mut clean: Vec<(Vec3, Vec3)> = Vec::with_capacity(samples.len());
    for s in samples {
        let p = Vec3::from_array(s.position);
        let n = Vec3::from_array(s.normal);
        if p.is_finite() && n.is_finite() {
            if let Some(nn) = n.try_normalize() {
                clean.push((p, nn));
            }
        }
    }
    if clean.len() < 4 {
        return FittedSurfacePrimitive::None;
    }

    // 1. Cluster distinct normal directions (`cos(14 deg) = 0.9703`) to separate flat planes and
    //    sharp orthogonal box corners from continuously curving cylinders.
    let mut clusters: Vec<(Vec3, Vec<usize>)> = Vec::new();
    const CLUSTER_COS: f32 = 0.9703;
    for (idx, &(_, n)) in clean.iter().enumerate() {
        let mut matched = false;
        for (c_norm, members) in &mut clusters {
            if c_norm.dot(n) >= CLUSTER_COS {
                members.push(idx);
                let mut sum = Vec3::ZERO;
                for &mi in members.iter() {
                    sum += clean[mi].1;
                }
                *c_norm = sum.normalize_or(*c_norm);
                matched = true;
                break;
            }
        }
        if !matched {
            clusters.push((n, vec![idx]));
        }
    }
    clusters.sort_by_key(|a| std::cmp::Reverse(a.1.len()));

    // Check single dominant plane first.
    if let Some((best_n, best_idx)) = clusters.first() {
        if best_idx.len() == clean.len()
            || (clusters.len() == 1 && best_idx.len() >= 4)
        {
            let centroid = best_idx
                .iter()
                .map(|&i| clean[i].0)
                .fold(Vec3::ZERO, |a, b| a + b)
                / (best_idx.len() as f32);
            let mut sq_err = 0.0_f32;
            let mut max_err = 0.0_f32;
            for &i in best_idx {
                let d = (clean[i].0 - centroid).dot(*best_n).abs();
                sq_err += d * d;
                max_err = max_err.max(d);
            }
            if max_err <= 0.018 {
                return FittedSurfacePrimitive::Plane {
                    origin: centroid.to_array(),
                    normal: best_n.to_array(),
                    inlier_count: best_idx.len(),
                    rms_error_m: (sq_err / (best_idx.len() as f32)).sqrt(),
                };
            }
        }
    }

    // Check BoxCorner (exactly 2 dominant planar clusters nearly orthogonal, covering all/most hits).
    if clusters.len() >= 2 && clusters.len() <= 3 {
        let (na, ref ia) = clusters[0];
        let (nb, ref ib) = clusters[1];
        if ia.len() >= 2
            && ib.len() >= 2
            && ia.len() + ib.len() >= clean.len().saturating_sub(1)
            && na.dot(nb).abs() < 0.28
        {
            let ca = ia.iter().map(|&i| clean[i].0).fold(Vec3::ZERO, |a, b| a + b) / (ia.len() as f32);
            let cb = ib.iter().map(|&i| clean[i].0).fold(Vec3::ZERO, |a, b| a + b) / (ib.len() as f32);
            let max_a = ia.iter().map(|&i| (clean[i].0 - ca).dot(na).abs()).fold(0.0_f32, f32::max);
            let max_b = ib.iter().map(|&i| (clean[i].0 - cb).dot(nb).abs()).fold(0.0_f32, f32::max);
            if max_a <= 0.015 && max_b <= 0.015 {
                let line_dir = na.cross(nb).normalize_or(Vec3::Z);
                let corner_mid = 0.5 * (ca + cb);
                // Project ca/cb onto intersection line of both planes.
                let da = ca.dot(na);
                let db = cb.dot(nb);
                let n_dot = na.dot(nb);
                let denom = 1.0 - n_dot * n_dot;
                let corner_pt = if denom > 1e-4 {
                    let a_coef = (da - n_dot * db) / denom;
                    let b_coef = (db - n_dot * da) / denom;
                    let z_proj = line_dir * corner_mid.dot(line_dir);
                    na * a_coef + nb * b_coef + z_proj
                } else {
                    corner_mid
                };
                return FittedSurfacePrimitive::BoxCorner {
                    corner_point: corner_pt.to_array(),
                    normal_a: na.to_array(),
                    normal_b: nb.to_array(),
                    inlier_count: ia.len() + ib.len(),
                };
            }
        }
    }

    // 2. Deterministic pairwise RANSAC cylinder fit over normal-ray pairs.
    let m = clean.len();
    let mut best_cyl: Option<(Vec3, Vec3, f32, usize, f32)> = None;
    for i in 0..m {
        for j in (i + 1)..m {
            let (pi, ni) = clean[i];
            let (pj, nj) = clean[j];
            let cos_n = ni.dot(nj).clamp(-1.0, 1.0);
            let ang_deg = cos_n.acos().to_degrees();
            if ang_deg < 12.0 || ang_deg > 165.0 {
                continue;
            }
            let Some(mut axis) = ni.cross(nj).try_normalize() else {
                continue;
            };
            // Snap vertical trunks/pipes within 8 deg cleanly onto +Z, preserving tilted rails/branches.
            if axis.z.abs() > 0.990 {
                axis = Vec3::Z;
            } else if axis.z < 0.0 {
                axis = -axis;
            }

            let Some((center_perp, r_est)) = solve_2d_normal_ray_center(pi, ni, pj, nj, axis) else {
                continue;
            };
            if !(0.015..=1.50).contains(&r_est) {
                continue;
            }

            let tol = 0.010 + 0.06 * r_est;
            let mut inliers = 0usize;
            let mut sq_err = 0.0_f32;
            let mut centroid_axial = 0.0_f32;
            for &(pk, nk) in &clean {
                let p_perp = pk - axis * pk.dot(axis);
                let rad_vec = p_perp - center_perp;
                let r_k = rad_vec.length();
                let dist_err = (r_k - r_est).abs();
                let rad_dir = rad_vec.try_normalize().unwrap_or(nk);
                let n_perp = (nk - axis * nk.dot(axis)).normalize_or(rad_dir);
                if dist_err <= tol && n_perp.dot(rad_dir) >= 0.85 {
                    inliers += 1;
                    sq_err += dist_err * dist_err;
                    centroid_axial += pk.dot(axis);
                }
            }

            if inliers >= 4 && inliers * 2 >= m {
                let rms = (sq_err / (inliers as f32)).sqrt();
                let origin = center_perp + axis * (centroid_axial / (inliers as f32));
                let better = match best_cyl {
                    None => true,
                    Some((_, _, _, best_inliers, best_rms)) => {
                        inliers > best_inliers || (inliers == best_inliers && rms < best_rms)
                    }
                };
                if better {
                    best_cyl = Some((origin, axis, r_est, inliers, rms));
                }
            }
        }
    }

    if let Some((origin, axis, radius_m, inlier_count, rms_error_m)) = best_cyl {
        return FittedSurfacePrimitive::Cylinder {
            axis_origin: origin.to_array(),
            axis_dir: axis.to_array(),
            radius_m,
            inlier_count,
            rms_error_m,
        };
    }

    // Fallback to dominant plane if most samples form a noisy wall (>= 60% inliers).
    if let Some((best_n, best_idx)) = clusters.first() {
        if best_idx.len() * 5 >= clean.len() * 3 {
            let centroid = best_idx
                .iter()
                .map(|&i| clean[i].0)
                .fold(Vec3::ZERO, |a, b| a + b)
                / (best_idx.len() as f32);
            let mut inliers = 0usize;
            let mut sq_err = 0.0_f32;
            for &(p, n) in &clean {
                let d = (p - centroid).dot(*best_n).abs();
                if d <= 0.018 && n.dot(*best_n) >= CLUSTER_COS {
                    inliers += 1;
                    sq_err += d * d;
                }
            }
            if inliers >= 4 {
                return FittedSurfacePrimitive::Plane {
                    origin: centroid.to_array(),
                    normal: best_n.to_array(),
                    inlier_count: inliers,
                    rms_error_m: (sq_err / (inliers as f32)).sqrt(),
                };
            }
        }
    }

    FittedSurfacePrimitive::None
}

/// Refine a limb IK pin's pole/elbow/knee position around perceived world obstacles using the
/// bone-length-constrained + positive-tet-volume interaction mesh solver (`solve_interaction_mesh`).
///
/// Prevents limbs from clipping through nearby trees, walls, counters, or pipes (`4 cm+`) while
/// preserving exact anatomical segment lengths (`upper_len`, `lower_len`) and L/R chirality.
#[allow(clippy::too_many_arguments)]
pub fn refine_limb_pin_with_interaction_mesh(
    chest_world: Vec3,
    upper_world: Vec3,
    initial_pole_world: Vec3,
    target_world: Vec3,
    upper_len: f32,
    lower_len: f32,
    limb_radius_m: f32,
    obstacles: &[backlot_bridge::WorldObstacle],
) -> [f32; 3] {
    if obstacles.is_empty()
        || !chest_world.is_finite()
        || !upper_world.is_finite()
        || !initial_pole_world.is_finite()
        || !target_world.is_finite()
    {
        return initial_pole_world.to_array();
    }

    let l1 = if upper_len.is_finite() && upper_len > 0.05 {
        upper_len
    } else {
        (initial_pole_world - upper_world).length().max(0.10)
    };
    let l2 = if lower_len.is_finite() && lower_len > 0.05 {
        lower_len
    } else {
        (target_world - initial_pole_world).length().max(0.10)
    };

    let mut barriers = Vec::with_capacity(obstacles.len());
    for obs in obstacles {
        let c = Vec3::from_array(obs.center_world);
        let h = Vec3::from_array(obs.half_extents);
        let n = Vec3::from_array(obs.normal_toward_actor);
        if !c.is_finite() || !h.is_finite() {
            continue;
        }
        let hx = h.x.abs().max(0.02);
        let hy = h.y.abs().max(0.02);
        let hz = h.z.abs().max(0.05);
        let r_xy = hx.max(hy);
        let round_pillar = matches!(
            obs.kind,
            backlot_bridge::ObstacleKind::Prop | backlot_bridge::ObstacleKind::StaticWorld
        ) && (hx - hy).abs() <= 0.25 * r_xy
            && hz >= 1.4 * r_xy
            && r_xy <= 1.2;

        if round_pillar {
            barriers.push(SurfaceObstacleBarrier::Cylinder {
                axis_origin: c,
                axis_dir: Vec3::Z,
                radius_m: r_xy,
                half_height_m: hz,
            });
        } else if let Some(nn) = n.is_finite().then_some(n).and_then(|v| v.try_normalize()) {
            // Surface face closest to the actor along `nn`.
            let extent_along_n = hx * nn.x.abs() + hy * nn.y.abs() + hz * nn.z.abs();
            barriers.push(SurfaceObstacleBarrier::Plane {
                origin: c + nn * extent_along_n,
                normal: nn,
            });
        }
    }
    if barriers.is_empty() {
        return initial_pole_world.to_array();
    }

    let rest = [chest_world, upper_world, initial_pole_world, target_world];
    let safe_r = if limb_radius_m.is_finite() {
        limb_radius_m.clamp(0.015, 0.20)
    } else {
        0.035
    };
    let nodes = vec![
        InteractionNode {
            id: 0,
            rest_pos: chest_world,
            target_pos: chest_world,
            inv_mass: 0.0,
            limb_radius_m: safe_r,
        },
        InteractionNode {
            id: 1,
            rest_pos: upper_world,
            target_pos: upper_world,
            inv_mass: 0.0,
            limb_radius_m: safe_r,
        },
        InteractionNode {
            id: 2,
            rest_pos: initial_pole_world,
            target_pos: initial_pole_world,
            inv_mass: 1.0,
            limb_radius_m: safe_r,
        },
        InteractionNode {
            id: 3,
            rest_pos: target_world,
            target_pos: target_world,
            inv_mass: 0.0,
            limb_radius_m: safe_r,
        },
    ];
    let bones = vec![
        BoneLengthConstraint { a: 1, b: 2, rest_len_m: l1 },
        BoneLengthConstraint { a: 2, b: 3, rest_len_m: l2 },
    ];
    let edges = vec![InteractionEdge {
        a: 0,
        b: 2,
        rest_delta: initial_pole_world - chest_world,
        weight: 0.35,
        preserve_direction: true,
    }];
    let tets = TetVolumeCell::from_rest_positions([0, 1, 2, 3], &rest, 0.20)
        .into_iter()
        .collect();

    let spec = InteractionMeshSpec {
        nodes,
        bones,
        edges,
        tets,
        obstacles: barriers,
    };
    let solved = solve_interaction_mesh(
        &spec,
        &InteractionMeshSolverConfig {
            iterations: 12,
            edge_stiffness: 0.30,
            target_pull_stiffness: 0.25,
            volume_stiffness: 0.85,
        },
    );
    let pole = solved.positions.get(2).copied().unwrap_or(initial_pole_world);
    if pole.is_finite() {
        pole.to_array()
    } else {
        initial_pole_world.to_array()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_two_arm_pipe_mesh(
        pipe_radius_m: f32,
        hand_l_target: Vec3,
        hand_r_target: Vec3,
    ) -> (InteractionMeshSpec, InteractionMeshSolveResult) {
        // Nodes:
        // 0: pelvis (pinned)
        // 1: chest (pinned)
        // 2: shoulder_l (pinned)
        // 3: shoulder_r (pinned)
        // 4: elbow_l (free, inv_mass = 1.0)
        // 5: elbow_r (free, inv_mass = 1.0)
        // 6: hand_l (pinned to target surface)
        // 7: hand_r (pinned to target surface)
        // 8: surface_center (pinned)
        let l1 = 0.28_f32;
        let l2 = 0.25_f32;

        let rest = [
            Vec3::new(0.0, 0.0, 0.92),
            Vec3::new(0.0, 0.0, 1.32),
            Vec3::new(0.18, 0.0, 1.38),
            Vec3::new(-0.18, 0.0, 1.38),
            Vec3::new(0.24, -0.18, 1.22),
            Vec3::new(-0.24, -0.18, 1.22),
            Vec3::new(0.08, -0.38, 1.25),
            Vec3::new(-0.08, -0.38, 1.25),
            Vec3::new(0.0, -0.45, 1.25),
        ];

        let mut nodes = vec![
            InteractionNode { id: 0, rest_pos: rest[0], target_pos: rest[0], inv_mass: 0.0, limb_radius_m: 0.12 },
            InteractionNode { id: 1, rest_pos: rest[1], target_pos: rest[1], inv_mass: 0.0, limb_radius_m: 0.12 },
            InteractionNode { id: 2, rest_pos: rest[2], target_pos: rest[2], inv_mass: 0.0, limb_radius_m: 0.05 },
            InteractionNode { id: 3, rest_pos: rest[3], target_pos: rest[3], inv_mass: 0.0, limb_radius_m: 0.05 },
            InteractionNode { id: 4, rest_pos: rest[4], target_pos: rest[4], inv_mass: 1.0, limb_radius_m: 0.04 },
            InteractionNode { id: 5, rest_pos: rest[5], target_pos: rest[5], inv_mass: 1.0, limb_radius_m: 0.04 },
            InteractionNode { id: 6, rest_pos: rest[6], target_pos: hand_l_target, inv_mass: 0.0, limb_radius_m: 0.035 },
            InteractionNode { id: 7, rest_pos: rest[7], target_pos: hand_r_target, inv_mass: 0.0, limb_radius_m: 0.035 },
            InteractionNode { id: 8, rest_pos: rest[8], target_pos: Vec3::new(0.0, -0.45, 1.25), inv_mass: 0.0, limb_radius_m: 0.0 },
        ];

        // Exact rest lengths for upper & lower arms.
        let l1_actual = (rest[4] - rest[2]).length();
        let l2_actual = (rest[6] - rest[4]).length();
        let _ = (l1, l2);

        let bones = vec![
            BoneLengthConstraint { a: 2, b: 4, rest_len_m: l1_actual },
            BoneLengthConstraint { a: 4, b: 6, rest_len_m: l2_actual },
            BoneLengthConstraint { a: 3, b: 5, rest_len_m: l1_actual },
            BoneLengthConstraint { a: 5, b: 7, rest_len_m: l2_actual },
        ];

        let edges = vec![
            InteractionEdge { a: 4, b: 5, rest_delta: rest[5] - rest[4], weight: 0.8, preserve_direction: true },
            InteractionEdge { a: 1, b: 4, rest_delta: rest[4] - rest[1], weight: 0.5, preserve_direction: true },
            InteractionEdge { a: 1, b: 5, rest_delta: rest[5] - rest[1], weight: 0.5, preserve_direction: true },
        ];

        let mut tets = Vec::new();
        if let Some(t) = TetVolumeCell::from_rest_positions([1, 4, 6, 8], &rest, 0.15) {
            tets.push(t);
        }
        if let Some(t) = TetVolumeCell::from_rest_positions([1, 5, 7, 8], &rest, 0.15) {
            tets.push(t);
        }
        if let Some(t) = TetVolumeCell::from_rest_positions([0, 1, 4, 5], &rest, 0.15) {
            tets.push(t);
        }

        let obs = SurfaceObstacleBarrier::Cylinder {
            axis_origin: Vec3::new(0.0, -0.45, 1.0),
            axis_dir: Vec3::Z,
            radius_m: pipe_radius_m,
            half_height_m: 1.5,
        };
        nodes[4].target_pos = rest[4];
        nodes[5].target_pos = rest[5];

        let spec = InteractionMeshSpec {
            nodes,
            bones,
            edges,
            tets,
            obstacles: vec![obs],
        };
        let res = solve_interaction_mesh(&spec, &InteractionMeshSolverConfig::default());
        (spec, res)
    }

    #[test]
    fn interaction_mesh_retargets_4cm_pipe_to_70cm_tree_without_inversion_or_stretch() {
        // 1. Thin 4 cm diameter pipe (`r = 0.02 m`): hands nearly meet across pipe,
        //    ZERO sliver-tet inversion and elbows never swap L/R chirality!
        let (pipe_spec, pipe_res) = build_two_arm_pipe_mesh(
            0.02,
            Vec3::new(0.03, -0.43, 1.25),
            Vec3::new(-0.03, -0.43, 1.25),
        );
        assert_eq!(pipe_res.inverted_tet_count, 0, "4 cm pipe must have 0 inverted tets");
        assert!(
            pipe_res.max_bone_length_error_m < 0.001,
            "bone stretch exceeded 1 mm on pipe: {:.5} m",
            pipe_res.max_bone_length_error_m
        );
        assert!(
            pipe_res.max_surface_penetration_m < 0.001,
            "limb penetrated 4 cm pipe: {:.5} m",
            pipe_res.max_surface_penetration_m
        );
        // Chirality preserved: left elbow stays +X, right elbow stays -X!
        assert!(pipe_res.positions[4].x > 0.08 && pipe_res.positions[5].x < -0.08);
        assert!((pipe_res.positions[6] - pipe_spec.nodes[6].target_pos).length() < 1e-4);

        // 2. Wide 70 cm diameter tree trunk (`r = 0.35 m`): arms wrap cleanly around trunk!
        let (_tree_spec, tree_res) = build_two_arm_pipe_mesh(
            0.35,
            Vec3::new(0.32, -0.18, 1.25),
            Vec3::new(-0.32, -0.18, 1.25),
        );
        assert_eq!(tree_res.inverted_tet_count, 0, "70 cm tree must have 0 inverted tets");
        assert!(
            tree_res.max_bone_length_error_m < 0.002,
            "bone stretch exceeded 2 mm on 70 cm tree: {:.5} m",
            tree_res.max_bone_length_error_m
        );
        assert!(
            tree_res.max_surface_penetration_m < 0.001,
            "limb penetrated tree trunk: {:.5} m",
            tree_res.max_surface_penetration_m
        );
    }

    #[test]
    fn interaction_mesh_preserves_spatial_contacts_across_25cm_slope_and_height_mismatch() {
        // Actor A (0.85x) pelvis/shoulder reaching Actor B (1.15x) down a 25 cm hill.
        let rest = [
            Vec3::new(0.0, 0.0, 1.20),   // 0: A shoulder (pinned)
            Vec3::new(0.12, -0.22, 1.05), // 1: A elbow (free)
            Vec3::new(0.0, -0.42, 1.02),  // 2: A hand (free -> attracted toward target)
            Vec3::new(0.0, -0.45, 1.32),  // 3: B target landmark (pinned on hill)
        ];
        let l1 = (rest[1] - rest[0]).length();
        let l2 = (rest[2] - rest[1]).length();
        let b_hill_target = Vec3::new(0.0, -0.44, 1.07); // -25 cm slope drop

        let spec = InteractionMeshSpec {
            nodes: vec![
                InteractionNode { id: 0, rest_pos: rest[0], target_pos: Vec3::new(0.0, 0.0, 1.08), inv_mass: 0.0, limb_radius_m: 0.05 },
                InteractionNode { id: 1, rest_pos: rest[1], target_pos: rest[1], inv_mass: 1.0, limb_radius_m: 0.04 },
                InteractionNode { id: 2, rest_pos: rest[2], target_pos: rest[2], inv_mass: 1.0, limb_radius_m: 0.035 },
                InteractionNode { id: 3, rest_pos: rest[3], target_pos: b_hill_target, inv_mass: 0.0, limb_radius_m: 0.0 },
            ],
            bones: vec![
                BoneLengthConstraint { a: 0, b: 1, rest_len_m: l1 },
                BoneLengthConstraint { a: 1, b: 2, rest_len_m: l2 },
            ],
            edges: vec![
                InteractionEdge { a: 2, b: 3, rest_delta: Vec3::new(0.0, -0.02, 0.0), weight: 1.0, preserve_direction: true },
            ],
            tets: Vec::new(),
            obstacles: vec![SurfaceObstacleBarrier::Plane {
                origin: Vec3::new(0.0, -0.46, 0.0),
                normal: Vec3::Y,
            }],
        };

        let res = solve_interaction_mesh(
            &spec,
            &InteractionMeshSolverConfig {
                iterations: 32,
                edge_stiffness: 0.85,
                target_pull_stiffness: 0.1,
                volume_stiffness: 0.85,
            },
        );
        assert!(res.max_bone_length_error_m < 0.001);
        assert!(res.max_surface_penetration_m < 0.001);
        let contact_gap = (res.positions[2] - (b_hill_target - Vec3::new(0.0, -0.02, 0.0))).length();
        assert!(contact_gap < 0.03, "expected close slope contact preservation, got {contact_gap:.4} m");
    }

    #[test]
    fn ransac_surface_fitter_distinguishes_4cm_pipe_60cm_tree_wall_and_90deg_box_corner() {
        // 1. 4 cm diameter vertical pipe (`r = 0.020 m`)
        let pipe_center = Vec3::new(2.0, 5.0, 1.0);
        let mut pipe_hits = Vec::new();
        for deg in [-75.0_f32, -45.0, -15.0, 15.0, 45.0, 75.0] {
            let rad = deg.to_radians();
            let n = Vec3::new(rad.sin(), rad.cos(), 0.0).normalize();
            pipe_hits.push(SurfaceProbeSample {
                position: (pipe_center + n * 0.020 + Vec3::new(0.0, 0.0, deg * 0.002)).to_array(),
                normal: n.to_array(),
            });
        }
        match fit_surface_primitive_ransac(&pipe_hits) {
            FittedSurfacePrimitive::Cylinder { radius_m, inlier_count, rms_error_m, .. } => {
                assert!(
                    (radius_m - 0.020).abs() < 0.002,
                    "4 cm pipe radius error > 2 mm: {radius_m:.5}"
                );
                assert_eq!(inlier_count, pipe_hits.len());
                assert!(rms_error_m < 0.002);
            }
            other => panic!("expected Cylinder for 4 cm pipe, got {other:?}"),
        }

        // 2. 60 cm diameter tree trunk (`r = 0.30 m`)
        let tree_center = Vec3::new(-4.0, 1.5, 1.2);
        let mut tree_hits = Vec::new();
        for deg in [-65.0_f32, -35.0, -10.0, 10.0, 35.0, 65.0] {
            let rad = deg.to_radians();
            let n = Vec3::new(rad.sin(), rad.cos(), 0.0).normalize();
            tree_hits.push(SurfaceProbeSample {
                position: (tree_center + n * 0.30).to_array(),
                normal: n.to_array(),
            });
        }
        match fit_surface_primitive_ransac(&tree_hits) {
            FittedSurfacePrimitive::Cylinder { radius_m, inlier_count, .. } => {
                assert!((radius_m - 0.30).abs() < 0.005, "tree radius={radius_m:.5}");
                assert_eq!(inlier_count, tree_hits.len());
            }
            other => panic!("expected Cylinder for 60 cm tree, got {other:?}"),
        }

        // 3. Flat wall (`normal = [0, 1, 0]`)
        let wall_hits: Vec<SurfaceProbeSample> = (-2..=2)
            .map(|i| SurfaceProbeSample {
                position: [i as f32 * 0.25, 3.0, 1.0 + (i % 2) as f32 * 0.3],
                normal: [0.0, 1.0, 0.0],
            })
            .collect();
        match fit_surface_primitive_ransac(&wall_hits) {
            FittedSurfacePrimitive::Plane { normal, rms_error_m, .. } => {
                assert!(Vec3::from_array(normal).angle_between(Vec3::Y).to_degrees() < 1.0);
                assert!(rms_error_m < 1e-4);
            }
            other => panic!("expected Plane for flat wall, got {other:?}"),
        }

        // 4. 90-deg box corner: MUST NEVER be misclassified as Cylinder (`TreeLean`)!
        let mut corner_hits = Vec::new();
        for k in 1..=3 {
            corner_hits.push(SurfaceProbeSample {
                position: [0.0, k as f32 * 0.15, 1.0],
                normal: [1.0, 0.0, 0.0],
            });
            corner_hits.push(SurfaceProbeSample {
                position: [k as f32 * 0.15, 0.0, 1.0],
                normal: [0.0, 1.0, 0.0],
            });
        }
        match fit_surface_primitive_ransac(&corner_hits) {
            FittedSurfacePrimitive::BoxCorner { inlier_count, .. } => {
                assert_eq!(inlier_count, 6);
            }
            other => panic!("90-deg box corner must classify as BoxCorner, got {other:?}"),
        }
    }

    #[test]
    fn interaction_mesh_handles_nan_and_degenerate_inputs_safely() {
        let spec = InteractionMeshSpec {
            nodes: vec![
                InteractionNode {
                    id: 0,
                    rest_pos: Vec3::ZERO,
                    target_pos: Vec3::splat(f32::NAN),
                    inv_mass: 1.0,
                    limb_radius_m: f32::INFINITY,
                },
                InteractionNode {
                    id: 1,
                    rest_pos: Vec3::Y,
                    target_pos: Vec3::Y,
                    inv_mass: 1.0,
                    limb_radius_m: 0.04,
                },
            ],
            bones: vec![BoneLengthConstraint { a: 0, b: 1, rest_len_m: 1.0 }],
            edges: Vec::new(),
            tets: Vec::new(),
            obstacles: Vec::new(),
        };
        let res = solve_interaction_mesh(&spec, &InteractionMeshSolverConfig::default());
        assert_eq!(res.positions.len(), 2);
        assert!(res.positions.iter().all(|p| p.is_finite()));
        assert_eq!(
            fit_surface_primitive_ransac(&[SurfaceProbeSample {
                position: [f32::NAN, 0.0, 0.0],
                normal: [0.0, 0.0, 1.0],
            }]),
            FittedSurfacePrimitive::None
        );
    }
}
