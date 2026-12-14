//! Optimistic residuals for one contact in one frame, independent of the solver.
use crate::support_alignment::Support;
use glam::{DVec3, Vec3};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Endpoint {
    pub support: Support,
    pub root_m: f32,
    /// Displacement relative to the root. Zero for locked joints. For an elbow
    /// affected by a hand solve, supply a conservative cap with `arm = None`.
    pub hand_m: f32,
    pub arm: Option<Arm>,
}

/// All measurements from the same scaled pose in scene coordinates, in metres.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Arm {
    pub shoulder_to_hand: Vec3,
    pub upper_m: f32,
    pub lower_m: f32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Bounds {
    /// Root support and joint displacement caps alone.
    pub budget_mm: f32,
    /// Strongest relaxation using at least one arm. Zero without mobile hands.
    pub anatomy_mm: f32,
    /// Lower bound on residual error. Zero does not establish feasibility.
    pub minimum_mm: f32,
}

// Allowed displacement vectors, in double precision for nearly tangent shells.
#[derive(Clone, Copy)]
struct Shell {
    center: DVec3,
    inner: f64,
    outer: f64,
}

impl Endpoint {
    fn shells(self) -> Result<(Shell, Option<Shell>), String> {
        if !self.root_m.is_finite()
            || self.root_m < 0.
            || (self.support == Support::Fixed && self.root_m != 0.)
            || !self.hand_m.is_finite()
            || self.hand_m < 0.
        {
            return Err("invalid support or displacement limit".into());
        }
        let budget = Shell {
            center: DVec3::ZERO,
            inner: 0.,
            outer: self.hand_m.into(),
        };
        let Some(arm) = self.arm.filter(|_| self.hand_m > 0.) else {
            return Ok((budget, None));
        };
        if !arm.shoulder_to_hand.is_finite()
            || [arm.upper_m, arm.lower_m]
                .iter()
                .any(|l| !l.is_finite() || *l <= 1e-4)
        {
            return Err("non-finite or degenerate arm chain".into());
        }
        let (u, l) = (f64::from(arm.upper_m), f64::from(arm.lower_m));
        let center = -arm.shoulder_to_hand.as_dvec3();
        let reach = center.length();
        let (inner, outer) = ((u - l).abs(), u + l);
        let tolerance = 8. * f64::from(f32::EPSILON) * outer;
        if reach < inner - tolerance || reach > outer + tolerance {
            return Err("arm lengths inconsistent with shoulder-to-hand vector".into());
        }
        // Preserve zero adjustment even if f32 rounding put the starting pose
        // just outside the shell at full extension or full flexion.
        let anatomy = Shell {
            center,
            inner: inner.min(reach),
            outer: outer.max(reach),
        };
        Ok((budget, Some(anatomy)))
    }
}

/// `drift` is scaled (A - B) minus authored (A - B), before any adjustments.
/// A root can spend its whole budget on this pair. Shared roots, other contacts,
/// temporal constraints, pole checks and IK soft limits can all raise the error.
pub fn bounds(drift: Vec3, a: Endpoint, b: Endpoint) -> Result<Bounds, String> {
    if !drift.is_finite() {
        return Err("non-finite contact drift".into());
    }
    let (cap_a, arm_a) = a.shells()?;
    let (cap_b, arm_b) = b.shells()?;
    let (mut floor, mut free) = (0_f64, 0_f64);
    for e in [a, b] {
        match e.support {
            Support::Fixed => {}
            Support::Floor => floor += f64::from(e.root_m),
            Support::Free => free += f64::from(e.root_m),
        }
    }
    let residual = |left: Shell, right: Shell| {
        let d = drift.as_dvec3() + (left.center - right.center);
        // Relative floor motion is an XY disk. It changes the distance of
        // the centers over this interval while preserving the Z component.
        let xy = d.truncate().length();
        let near = (xy - floor).max(0.).hypot(d.z);
        let far = (xy + floor).hypot(d.z);
        // By the triangle inequalities, the difference of two radial
        // vectors spans another shell. Its gap to [near, far] is the least
        // residual before free roots spend their combined 3D radius.
        let inner = (left.inner - right.outer)
            .max(right.inner - left.outer)
            .max(0.);
        let outer = left.outer + right.outer;
        ((near - outer).max(inner - far) - free).max(0.) * 1000.
    };
    let budget_mm = residual(cap_a, cap_b) as f32;
    // Each mobile hand obeys BOTH its cap and its shell. Dropping either
    // constraint is optimistic, so take the maximum across relaxations.
    let mut anatomy = 0_f64;
    if let Some(left) = arm_a {
        anatomy = anatomy.max(residual(left, cap_b));
    }
    if let Some(right) = arm_b {
        anatomy = anatomy.max(residual(cap_a, right));
    }
    if let (Some(left), Some(right)) = (arm_a, arm_b) {
        anatomy = anatomy.max(residual(left, right));
    }
    let anatomy_mm = anatomy as f32;
    let minimum_mm = budget_mm.max(anatomy_mm);
    if !minimum_mm.is_finite() {
        return Err("contact residual exceeds millimetre range".into());
    }
    Ok(Bounds {
        budget_mm,
        anatomy_mm,
        minimum_mm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCKED: Endpoint = Endpoint {
        support: Support::Fixed,
        root_m: 0.,
        hand_m: 0.,
        arm: None,
    };

    fn hand(v: Vec3) -> Endpoint {
        Endpoint {
            hand_m: 1.,
            arm: Some(Arm {
                shoulder_to_hand: v,
                upper_m: 0.375,
                lower_m: 0.125,
            }),
            ..LOCKED
        }
    }

    #[test]
    fn floor_then_free_root_and_elbow_caps() {
        let a = Endpoint {
            support: Support::Floor,
            root_m: 0.125,
            ..LOCKED
        };
        let b = Endpoint {
            support: Support::Free,
            root_m: 0.125,
            hand_m: 0.25,
            ..LOCKED
        };
        let result = bounds(Vec3::new(0., 0.5, 0.5), a, b).unwrap();
        assert_eq!(result.budget_mm, 250.);
        assert_eq!(result.anatomy_mm, 0.);
        assert_eq!(bounds(Vec3::Z, a, a).unwrap().minimum_mm, 1000.);
        assert_eq!(bounds(Vec3::X, a, a).unwrap().minimum_mm, 750.);
    }

    #[test]
    fn folded_and_extended_shell_boundaries_respect_floor_support() {
        let a = hand(Vec3::Z * 0.25);
        let floor = Endpoint {
            support: Support::Floor,
            root_m: 0.125,
            ..LOCKED
        };
        for (z, expected) in [(0.25, 125.), (-0.375, 125.), (0., 0.), (-0.25, 0.)] {
            let result = bounds(Vec3::Z * z, a, floor).unwrap();
            assert_eq!(result.budget_mm, 0.);
            assert_eq!(result.anatomy_mm, expected);
            assert_eq!(bounds(-Vec3::Z * z, floor, a).unwrap().minimum_mm, expected);
        }
        for z in [-0.25 + f32::EPSILON, -0.25 - f32::EPSILON] {
            let result = bounds(Vec3::Z * z, a, LOCKED).unwrap();
            assert_eq!(result.minimum_mm, (-0.25 - z).max(0.) * 1000.);
        }
    }

    #[test]
    fn two_hands_can_be_limited_by_both_shells_or_one_partners_cap() {
        let a = hand(Vec3::X * 0.5);
        let mut b = hand(-Vec3::X * 0.5);
        // Neither hand can extend any further, despite generous caps.
        assert_eq!(bounds(-Vec3::X * 0.125, a, b).unwrap().anatomy_mm, 125.);
        b = hand(Vec3::X * 0.5);
        b.hand_m = 0.0625;
        assert_eq!(bounds(-Vec3::X * 0.125, a, b).unwrap().anatomy_mm, 62.5);
        b.hand_m = 0.;
        assert_eq!(bounds(-Vec3::X * 0.125, a, b).unwrap().anatomy_mm, 125.);
    }

    #[test]
    fn constructed_poses_never_beat_the_bound() {
        let start = Vec3::X * 0.25;
        let mut a = hand(start);
        a.support = Support::Floor;
        a.root_m = 0.125;
        let mut b = hand(-start);
        b.support = Support::Free;
        b.root_m = 0.0625;
        let directions = [Vec3::X, -Vec3::X, Vec3::Y, Vec3::Z, -Vec3::Z];
        for u in directions {
            for l in directions {
                let da = u * 0.375 + l * 0.125 - start;
                let db = l * 0.375 - u * 0.125 + start;
                a.hand_m = da.length() + 1e-6;
                b.hand_m = db.length() + 1e-6;
                let correction = da - db + Vec3::Y * a.root_m - u * b.root_m;
                for error in [Vec3::ZERO, l * 0.125] {
                    let result = bounds(error - correction, a, b).unwrap();
                    assert!(result.minimum_mm <= error.length() * 1000.);
                }
            }
        }
    }

    #[test]
    fn rejects_invalid_limits_chains_and_nonfinite_residuals() {
        let mut a = hand(Vec3::X * 0.5);
        assert!(bounds(Vec3::NAN, a, LOCKED).is_err());
        assert!(bounds(Vec3::splat(f32::MAX), a, LOCKED).is_err());
        assert!(bounds(Vec3::ZERO, hand(Vec3::ZERO), LOCKED).is_err());
        for invalid in [0., -1., f32::NAN, f32::INFINITY] {
            a.arm.as_mut().unwrap().upper_m = invalid;
            assert!(bounds(Vec3::ZERO, a, LOCKED).is_err());
        }
        a.hand_m = -1.;
        assert!(bounds(Vec3::ZERO, a, LOCKED).is_err());
    }
}
