//! Signed clearance for offline checks against one fixed oriented box.

type Point = [f64; 3];

fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

// Rows of the inverse rotation. Scale before normalization to avoid overflow
// and underflow even for quaternions far from unit length.
fn inverse_rotation(q: [f64; 4]) -> Option<[Point; 3]> {
    let scale = q.iter().fold(0.0_f64, |s, x| s.max(x.abs()));
    if scale == 0.0 || !q.iter().all(|x| x.is_finite()) {
        return None;
    }
    let [x, y, z, w] = q.map(|v| v / scale);
    let k = 2.0 / (x * x + y * y + z * z + w * w);
    Some([
        [
            1.0 - k * (y * y + z * z),
            k * (x * y + w * z),
            k * (x * z - w * y),
        ],
        [
            k * (x * y - w * z),
            1.0 - k * (x * x + z * z),
            k * (y * z + w * x),
        ],
        [
            k * (x * z + w * y),
            k * (y * z - w * x),
            1.0 - k * (x * x + y * y),
        ],
    ])
}

fn box_sdf(p: Point, h: Point) -> f64 {
    let [x, y, z] = std::array::from_fn(|i| p[i].abs() - h[i]);
    let inside = x.max(y).max(z).min(0.0);
    inside + x.max(0.0).hypot(y.max(0.0)).hypot(z.max(0.0))
}

/// Minimum signed box distance along the capsule axis, less its radius (meters).
/// Negative values measure SDF overlap, which need not equal the translation
/// needed to separate a long capsule. The same query covers a sphere traveling
/// linearly from start to end. The quaternion rotates box-local axes into world
/// coordinates and is normalized internally.
///
/// Returns None for nonfinite inputs, a zero quaternion, negative radius,
/// nonpositive half-extents, or lengths/coordinates above f64::MAX / 256
/// in magnitude (headroom for intermediate sums). Analytic in real arithmetic.
/// Like any floating-point distance test, accuracy near contact depends on the
/// scale of the input coordinates and segment length. Use a tolerance in QA.
pub fn capsule_obb_clearance_m(
    start: Point,
    end: Point,
    radius: f64,
    center: Point,
    half_extents: Point,
    rotation_xyzw: [f64; 4],
) -> Option<f64> {
    let h = half_extents;
    if radius < 0.0
        || h.iter().any(|&v| v <= 0.0)
        || !start
            .iter()
            .chain(&end)
            .chain(&center)
            .chain(&h)
            .chain([&radius])
            .all(|v| v.abs() <= f64::MAX / 256.0)
    {
        return None;
    }
    let rows = inverse_rotation(rotation_xyzw)?;
    let local = |p: Point| {
        let delta = std::array::from_fn(|i| p[i] - center[i]);
        rows.map(|row| dot(row, delta))
    };
    let a = local(start);
    let b = local(end);
    let d: Point = std::array::from_fn(|i| b[i] - a[i]);
    let mut best = box_sdf(a, h).min(box_sdf(b, h));
    if d == [0.0; 3] {
        return Some(best - radius);
    }
    let at = |t: f64| std::array::from_fn(|i| d[i].mul_add(t, a[i]));

    // Inside, the SDF is the upper envelope of six affine face distances.
    // Its minimum occurs at an endpoint or a pairwise intersection.
    // Also split the segment wherever it crosses a face plane.
    let mut cuts = [0.0; 8];
    cuts[1] = 1.0;
    let mut n = 2;
    let faces: [(f64, f64); 6] = std::array::from_fn(|j| {
        let i = j / 2;
        let sign = if j % 2 == 0 { 1.0 } else { -1.0 };
        (sign * a[i] - h[i], sign * d[i])
    });
    for (j, &(c, m)) in faces.iter().enumerate() {
        if m != 0.0 {
            let t = -c / m;
            if t > 0.0 && t < 1.0 {
                cuts[n] = t;
                n += 1;
                best = best.min(box_sdf(at(t), h));
            }
        }
        for &(other, slope) in &faces[..j] {
            if m != slope {
                let t = (other - c) / (m - slope);
                if t > 0.0 && t < 1.0 {
                    best = best.min(box_sdf(at(t), h));
                }
            }
        }
    }

    // Outside, each open interval has a fixed set of violated slabs. The
    // squared distance there is |offset + velocity*t|^2, so check its vertex.
    cuts[..n].sort_unstable_by(f64::total_cmp);
    for pair in cuts[..n].windows(2) {
        let mid = at((pair[0] + pair[1]) * 0.5);
        let mut velocity = [0.0; 3];
        let mut offset = [0.0; 3];
        for i in 0..3 {
            if mid[i].abs() > h[i] {
                velocity[i] = d[i];
                offset[i] = a[i] - h[i].copysign(mid[i]);
            }
        }
        let scale = velocity.iter().fold(0.0_f64, |s, x| s.max(x.abs()));
        if scale > 0.0 {
            let unit = velocity.map(|x| x / scale);
            let t = -dot(offset, unit) / dot(unit, unit) / scale;
            if t > pair[0] && t < pair[1] {
                best = best.min(box_sdf(at(t), h));
            }
        }
    }
    Some(best - radius)
}

/// Classification of minimum clearance over the entire frame interval.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum SweepCheck {
    /// Every subinterval has a lower bound strictly above the threshold.
    Clear,
    /// A computed clearance was at or below the threshold, including tangency.
    AtOrBelow,
    /// Refinement ended with a possible threshold crossing. Treat as unresolved.
    Unknown,
}

/// Check a capsule against a fixed box over one frame interval. Corresponding
/// axis endpoints interpolate linearly and radius is constant. This does not
/// bound curved paths (including rigid rotations) or a moving box.
///
/// In normalized time, each material point on the axis moves at most as fast
/// as the faster endpoint, by convexity. Signed box distance is 1-Lipschitz,
/// and taking the minimum over the axis preserves this bound. Thus on an
/// interval of width w the midpoint clearance minus speed*w/2 is a lower
/// bound in real arithmetic. We pad clear decisions for ordinary f64 rounding,
/// without claiming interval-arithmetic guarantees. Near equality, a sampled
/// hit may also reflect rounding.
///
/// At most 1023 midpoint checks plus the two frames. None denotes invalid
/// geometry (as in capsule_obb_clearance_m) or a nonfinite threshold.
pub fn swept_capsule_obb_check(
    from: [Point; 2],
    to: [Point; 2],
    radius: f64,
    center: Point,
    half_extents: Point,
    rotation_xyzw: [f64; 4],
    threshold_m: f64,
) -> Option<SweepCheck> {
    if !threshold_m.is_finite() {
        return None;
    }
    let sample = |axis: [Point; 2]| {
        capsule_obb_clearance_m(
            axis[0],
            axis[1],
            radius,
            center,
            half_extents,
            rotation_xyzw,
        )
    };
    // Validate both frames before reporting either as a hit.
    let first = sample(from)?;
    let last = sample(to)?;
    if first.min(last) <= threshold_m {
        return Some(SweepCheck::AtOrBelow);
    }

    let delta: [Point; 2] = std::array::from_fn(|j| std::array::from_fn(|i| to[j][i] - from[j][i]));
    let [v0, v1] = delta.map(|[x, y, z]| x.hypot(y).hypot(z));
    let speed = v0.max(v1);
    let scale = from
        .iter()
        .chain(&to)
        .flatten()
        .chain(&center)
        .chain(&half_extents)
        .fold(radius.max(f64::MIN_POSITIVE), |s, x| s.max(x.abs()));
    let margin = scale * (256.0 * f64::EPSILON);

    // Depth-first traversal needs space for only one pending sibling per level.
    const LEVELS: usize = 10;
    let mut stack = [(0.5, 0.5, 1_usize); LEVELS];
    let mut pending = 1;
    let mut result = SweepCheck::Clear;
    while pending > 0 {
        pending -= 1;
        let (t, half_width, level) = stack[pending];
        let axis =
            std::array::from_fn(|j| std::array::from_fn(|i| delta[j][i].mul_add(t, from[j][i])));
        let distance = sample(axis)?;
        if distance <= threshold_m {
            return Some(SweepCheck::AtOrBelow);
        }
        if distance - speed * half_width - margin > threshold_m {
            continue;
        }
        if level == LEVELS || speed == 0.0 {
            // Keep searching siblings for a definite hit.
            result = SweepCheck::Unknown;
            continue;
        }
        let child = half_width * 0.5;
        stack[pending] = (t + child, child, level + 1);
        stack[pending + 1] = (t - child, child, level + 1);
        pending += 2;
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ZERO: Point = [0.0; 3];
    const ID: [f64; 4] = [0.0, 0.0, 0.0, 1.0];
    fn cube(a: Point, b: Point, r: f64) -> f64 {
        capsule_obb_clearance_m(a, b, r, ZERO, [1.0; 3], ID).unwrap()
    }
    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-12, "{actual} vs {expected}");
    }
    #[test]
    fn stationary_face_edge_corner_and_center() {
        for (p, sdf) in [
            ([2.0, 0.0, 0.0], 1.0),
            ([-4.0, 5.0, 0.0], 5.0),
            ([2.0, -3.0, 3.0], 3.0),
            (ZERO, -1.0),
        ] {
            near(cube(p, p, 0.25), sdf - 0.25);
        }
        near(cube([2.0; 3], [2.0; 3], 3.0_f64.sqrt()), 0.0);
    }
    #[test]
    fn through_sweep_with_clear_endpoints() {
        let a = [-7.0, 0.0, 0.0];
        let b = [2.0, 0.0, 0.0];
        assert!(cube(a, a, 0.1) > 0.0 && cube(b, b, 0.1) > 0.0);
        near(cube(a, b, 0.1), -1.1);
        near(cube(b, a, 0.1), -1.1);
    }
    #[test]
    fn deepest_inside_where_two_faces_tie() {
        near(cube([0.8, 0.0, 0.0], [0.0, 0.8, 0.0], 0.0), -0.6);
    }
    #[test]
    fn closest_edge_and_corner_between_plane_crossings() {
        for z in [0.0, 2.0] {
            near(
                cube([0.0, 4.0, z], [3.0, 1.0, z], 0.5),
                (2.0_f64 + f64::from(z > 1.0)).sqrt() - 0.5,
            );
        }
    }
    #[test]
    fn translated_rotated_box() {
        let p = [10.0, 6.0, 2.0];
        near(
            capsule_obb_clearance_m(
                p,
                p,
                0.25,
                [10.0, 3.0, 2.0],
                [2.0, 1.0, 1.0],
                [0.0, 0.0, 2.0, 2.0],
            )
            .unwrap(),
            0.75,
        );
    }
    #[test]
    fn positive_rotation_maps_local_x_onto_diagonal() {
        let theta = std::f64::consts::FRAC_PI_8;
        let p = [1.5, 1.5, 0.0];
        near(
            capsule_obb_clearance_m(
                p,
                p,
                0.0,
                ZERO,
                [2.0, 1.0, 1.0],
                [0.0, 0.0, theta.sin(), theta.cos()],
            )
            .unwrap(),
            1.5 * 2.0_f64.sqrt() - 2.0,
        );
    }
    #[test]
    fn malformed_inputs() {
        let h = [1.0; 3];
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX] {
            assert!(capsule_obb_clearance_m([bad; 3], ZERO, 0.0, ZERO, h, ID).is_none());
            assert!(capsule_obb_clearance_m(ZERO, ZERO, bad, ZERO, h, ID).is_none());
        }
        for q in [[0.0; 4], [f64::NAN; 4], [f64::INFINITY; 4]] {
            assert!(capsule_obb_clearance_m(ZERO, ZERO, 0.0, ZERO, h, q).is_none());
        }
        assert!(capsule_obb_clearance_m(ZERO, ZERO, -1.0, ZERO, h, ID).is_none());
        assert!(capsule_obb_clearance_m(ZERO, ZERO, 0.0, ZERO, ZERO, ID).is_none());
    }

    fn shaft(x: f64, y: f64) -> [Point; 2] {
        [[x, y, -4.0], [x, y, 4.0]]
    }
    fn sweep(a: [Point; 2], b: [Point; 2], threshold: f64) -> Option<SweepCheck> {
        swept_capsule_obb_check(a, b, 0.5, ZERO, [1.0; 3], ID, threshold)
    }
    #[test]
    fn fast_crossing_missed_by_both_frames_and_endpoint_paths() {
        let a = shaft(-30.0, 0.0);
        let b = shaft(50.0, 0.0);
        for axis in [a, b] {
            assert!(cube(axis[0], axis[1], 0.5) > 0.0);
        }
        for i in 0..2 {
            assert!(cube(a[i], b[i], 0.5) > 0.0);
        }
        assert_eq!(sweep(a, b, 0.0), Some(SweepCheck::AtOrBelow));
    }
    #[test]
    fn faster_second_endpoint_controls_bound() {
        let a = [[-4.0, 0.0, -4.0], [-4.0, 0.0, 4.0]];
        let b = [a[0], [28.0, 0.0, 4.0]];
        assert!(cube(a[0], a[1], 0.5) > 0.0 && cube(b[0], b[1], 0.5) > 0.0);
        assert_eq!(sweep(a, b, 0.0), Some(SweepCheck::AtOrBelow));
    }

    #[test]
    fn stationary_clearance_and_threshold_equality() {
        let a = shaft(2.0, 0.0);
        assert_eq!(sweep(a, a, 0.0), Some(SweepCheck::Clear));
        assert_eq!(sweep(a, a, 0.5), Some(SweepCheck::AtOrBelow));
    }
    #[test]
    fn tangent_sweep_and_near_misses() {
        let pass = |y| sweep(shaft(-3.0, y), shaft(3.0, y), 0.0);
        assert_eq!(pass(1.5), Some(SweepCheck::AtOrBelow));
        assert_eq!(pass(1.6), Some(SweepCheck::Clear));
        assert_eq!(pass(1.500001), Some(SweepCheck::Unknown));
    }
    #[test]
    fn invalid_second_frame_cannot_be_masked_by_initial_hit() {
        let a = shaft(0.0, 0.0);
        assert_eq!(sweep(a, shaft(f64::NAN, 0.0), 0.0), None);
        assert_eq!(sweep(a, a, f64::INFINITY), None);
        assert_eq!(
            swept_capsule_obb_check(a, a, -0.1, ZERO, [1.0; 3], ID, 0.0),
            None
        );
    }
}
