//! Contact-preserving auto-transitions and collision-free Bezier swept limb relocation.
//!
//! When transitioning between scene nodes or postures, naive joint-space quaternion
//! blending swings hands and feet along shortest-path chords straight through partner
//! torsos or floor planes, while re-pinning drops shared contacts for 1+ frames.
//! This module partitions outgoing and incoming contacts into:
//! - **shared locked contacts** (`0 mm` drift across the transition window),
//! - **relocating limbs** (routed along obstacle-repelled cubic Bezier arcs), and
//! - **released contacts** (dropped cleanly).

use std::collections::BTreeMap;

use backlot_bridge::{EntityHandle, LimbSlot};
use glam::{Quat, Vec3};

use crate::body_proxy::{capsule_vs_ellipsoid, OrientedCapsule, OrientedEllipsoid};

/// Minimum spatial separation (meters) that marks two same-key endpoints as relocating.
pub const SAME_KEY_RELOCATE_THRESHOLD_M: f32 = 0.04;

/// Safety margin (meters) added on top of `limb_radius_m` when clearing torso ellipsoids.
pub const SWEPT_ARC_SAFETY_MARGIN_M: f32 = 0.015;

/// Snapshot of an IK contact pin endpoint at the outgoing or incoming edge of a transition.
#[derive(Debug, Clone, PartialEq)]
pub struct TransitionPinEndpoint {
    pub actor: EntityHandle,
    pub limb: LimbSlot,
    pub target_key: String,
    pub target_world: Vec3,
    pub pole_world: Vec3,
    pub target_vel: Vec3,
}

/// Classification of contact pins across a transition edge.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TransitionContactPartition {
    pub shared_locked: Vec<TransitionPinEndpoint>,
    pub relocating: Vec<(TransitionPinEndpoint, TransitionPinEndpoint)>,
    pub released: Vec<(EntityHandle, LimbSlot)>,
}

/// Partition outgoing and incoming limb contact endpoints into `shared_locked`,
/// `relocating`, and `released`.
pub fn partition_transition_contacts(
    outgoing: &[TransitionPinEndpoint],
    incoming: &[TransitionPinEndpoint],
) -> TransitionContactPartition {
    let mut incoming_map: BTreeMap<(EntityHandle, u32), &TransitionPinEndpoint> = BTreeMap::new();
    for inc in incoming {
        incoming_map.insert((inc.actor, inc.limb as u32), inc);
    }

    let mut partition = TransitionContactPartition::default();
    let mut seen_out: BTreeMap<(EntityHandle, u32), ()> = BTreeMap::new();

    for out in outgoing {
        let key = (out.actor, out.limb as u32);
        if seen_out.contains_key(&key) {
            continue;
        }
        seen_out.insert(key, ());

        if let Some(&inc) = incoming_map.get(&key) {
            let dist_sq = if out.target_world.is_finite() && inc.target_world.is_finite() {
                (inc.target_world - out.target_world).length_squared()
            } else {
                0.0
            };
            let same_key = !out.target_key.is_empty() && out.target_key == inc.target_key;
            if same_key && dist_sq <= SAME_KEY_RELOCATE_THRESHOLD_M * SAME_KEY_RELOCATE_THRESHOLD_M
            {
                partition.shared_locked.push(inc.clone());
            } else {
                partition.relocating.push((out.clone(), inc.clone()));
            }
        } else {
            partition.released.push((out.actor, out.limb));
        }
    }

    partition
}

/// Collision-free cubic Bezier arc for smoothly relocating a limb effector around
/// partner torso ellipsoids and above a floor plane.
#[derive(Debug, Clone, PartialEq)]
pub struct SweptLimbArc {
    pub p0: Vec3,
    pub p1: Vec3,
    pub p2: Vec3,
    pub p3: Vec3,
    pub duration_sec: f32,
    pub obstacles: Vec<OrientedEllipsoid>,
    pub ground_z: Option<f32>,
    pub limb_radius_m: f32,
}

impl SweptLimbArc {
    /// Evaluate the collision-free world position at normalized transition progress `u in [0, 1]`.
    pub fn eval(&self, u: f32) -> Vec3 {
        let t = if u.is_finite() {
            u.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if t <= 1e-6 {
            return project_point_clear(
                sanitize_vec3(self.p0),
                &self.obstacles,
                self.ground_z,
                self.limb_radius_m,
                self.p3 - self.p0,
            );
        }
        if t >= 1.0 - 1e-6 {
            return project_point_clear(
                sanitize_vec3(self.p3),
                &self.obstacles,
                self.ground_z,
                self.limb_radius_m,
                self.p3 - self.p0,
            );
        }
        let raw = eval_cubic_bezier(self.p0, self.p1, self.p2, self.p3, t);
        project_point_clear(
            raw,
            &self.obstacles,
            self.ground_z,
            self.limb_radius_m,
            self.p3 - self.p0,
        )
    }

    /// Estimate finite-difference world velocity (m/s) along the arc at `u in [0, 1]`.
    pub fn eval_vel(&self, u: f32) -> Vec3 {
        let dur = self.duration_sec.max(1e-3);
        let t = if u.is_finite() {
            u.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let du = 1.0 / 64.0;
        let t0 = (t - du).max(0.0);
        let t1 = (t + du).min(1.0);
        let dt_u = (t1 - t0).max(1e-5);
        (self.eval(t1) - self.eval(t0)) / (dt_u * dur)
    }
}

/// Synthesize a cubic Bezier [`SweptLimbArc`] whose control points are pushed cleanly
/// outside all `obstacles` (expanded by `limb_radius_m + SWEPT_ARC_SAFETY_MARGIN_M`)
/// and above `ground_z + limb_radius_m`.
#[allow(clippy::too_many_arguments)]
pub fn synthesize_collision_free_limb_arc(
    start_world: Vec3,
    end_world: Vec3,
    start_vel: Vec3,
    end_vel: Vec3,
    duration_sec: f32,
    obstacles: &[OrientedEllipsoid],
    ground_z: Option<f32>,
    limb_radius_m: f32,
) -> SweptLimbArc {
    let p0 = sanitize_vec3(start_world);
    let p3 = sanitize_vec3(end_world);
    let sv = sanitize_vec3(start_vel);
    let ev = sanitize_vec3(end_vel);
    let dur = if duration_sec.is_finite() && duration_sec > 1e-3 {
        duration_sec
    } else {
        0.25
    };
    let radius = if limb_radius_m.is_finite() && limb_radius_m > 0.0 {
        limb_radius_m
    } else {
        0.03
    };

    let chord = p3 - p0;
    let dist = chord.length();
    let max_handle = (dist * 0.45).max(0.05);
    let clamp_handle = |v: Vec3| -> Vec3 {
        let len = v.length();
        if len > max_handle && len > 1e-6 {
            v * (max_handle / len)
        } else {
            v
        }
    };

    let third_t = dur / 3.0;
    let mut p1 = p0 + clamp_handle(sv * third_t);
    let mut p2 = p3 - clamp_handle(ev * third_t);

    // If endpoints sit near the same side or straight chord crosses obstacles with zero initial
    // velocity, seed subtle tangential relief before iterative Bernstein projection.
    if sv.length_squared() < 1e-5 && ev.length_squared() < 1e-5 {
        let dir = if dist > 1e-5 { chord / dist } else { Vec3::Y };
        let lateral = if dir.z.abs() < 0.9 {
            Vec3::Z.cross(dir).normalize_or_zero()
        } else {
            Vec3::X
        };
        let seed_bias = lateral * 0.02 + Vec3::Z * 0.02;
        p1 = p0.lerp(p3, 1.0 / 3.0) + seed_bias;
        p2 = p0.lerp(p3, 2.0 / 3.0) + seed_bias;
    }

    const SAMPLES: usize = 16;
    const ITERS: usize = 12;
    let margin = radius + SWEPT_ARC_SAFETY_MARGIN_M;

    for _ in 0..ITERS {
        let mut any_push = false;
        let mut delta_p1 = Vec3::ZERO;
        let mut delta_p2 = Vec3::ZERO;
        let mut weight_sum_1 = 0.0_f32;
        let mut weight_sum_2 = 0.0_f32;

        for s in 1..SAMPLES {
            let u = s as f32 / SAMPLES as f32;
            let pt = eval_cubic_bezier(p0, p1, p2, p3, u);
            let push = compute_clearance_push(pt, obstacles, ground_z, radius, margin, chord);
            if push.length_squared() > 1e-8 {
                any_push = true;
                let om = 1.0 - u;
                let b1 = 3.0 * om * om * u;
                let b2 = 3.0 * om * u * u;
                let denom = (b1 * b1 + b2 * b2).max(1e-5);
                delta_p1 += push * (b1 / denom);
                delta_p2 += push * (b2 / denom);
                weight_sum_1 += b1;
                weight_sum_2 += b2;
            }
        }

        if !any_push {
            break;
        }
        if weight_sum_1 > 1e-5 {
            p1 += delta_p1 / (weight_sum_1 + 1.0);
        }
        if weight_sum_2 > 1e-5 {
            p2 += delta_p2 / (weight_sum_2 + 1.0);
        }
        if let Some(gz) = ground_z {
            let min_z = gz + margin;
            if p1.z < min_z {
                p1.z = min_z;
            }
            if p2.z < min_z {
                p2.z = min_z;
            }
        }
    }

    SweptLimbArc {
        p0,
        p1,
        p2,
        p3,
        duration_sec: dur,
        obstacles: obstacles.to_vec(),
        ground_z,
        limb_radius_m: radius,
    }
}

/// Active per-scene auto-transition controller tracking shared locked contacts and
/// collision-free relocating Bezier arcs over a transition window.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveAutoTransition {
    pub elapsed_sec: f32,
    pub duration_sec: f32,
    pub relocating_arcs: BTreeMap<(EntityHandle, u32), SweptLimbArc>,
    pub shared_locked_targets: BTreeMap<(EntityHandle, u32), Vec3>,
}

impl ActiveAutoTransition {
    /// Construct an [`ActiveAutoTransition`] from a [`TransitionContactPartition`].
    /// Returns `None` if neither relocating arcs nor shared locked contacts exist.
    pub fn from_partition(
        partition: &TransitionContactPartition,
        duration_sec: f32,
        obstacles: &[OrientedEllipsoid],
        ground_z: Option<f32>,
    ) -> Option<Self> {
        if partition.shared_locked.is_empty() && partition.relocating.is_empty() {
            return None;
        }
        let dur = if duration_sec.is_finite() && duration_sec > 1e-3 {
            duration_sec
        } else {
            0.25
        };

        let mut relocating_arcs = BTreeMap::new();
        for (out_ep, inc_ep) in &partition.relocating {
            let radius = match out_ep.limb {
                LimbSlot::LeftHand | LimbSlot::RightHand => 0.032,
                LimbSlot::LeftFoot | LimbSlot::RightFoot => 0.045,
            };
            let arc = synthesize_collision_free_limb_arc(
                out_ep.target_world,
                inc_ep.target_world,
                out_ep.target_vel,
                inc_ep.target_vel,
                dur,
                obstacles,
                ground_z,
                radius,
            );
            relocating_arcs.insert((inc_ep.actor, inc_ep.limb as u32), arc);
        }

        let mut shared_locked_targets = BTreeMap::new();
        for locked in &partition.shared_locked {
            shared_locked_targets.insert((locked.actor, locked.limb as u32), locked.target_world);
        }

        Some(Self {
            elapsed_sec: 0.0,
            duration_sec: dur,
            relocating_arcs,
            shared_locked_targets,
        })
    }

    /// Advance transition clock by `dt` seconds. Returns `true` while transition remains active.
    pub fn advance(&mut self, dt: f32) -> bool {
        if dt.is_finite() && dt > 0.0 {
            self.elapsed_sec += dt;
        }
        self.elapsed_sec < self.duration_sec
    }

    /// Return the overridden world pin target for `(actor, limb)` during this transition, if any.
    pub fn override_pin_target(
        &self,
        actor: EntityHandle,
        limb: LimbSlot,
        _nominal_target: Vec3,
    ) -> Option<Vec3> {
        let key = (actor, limb as u32);
        if let Some(&locked) = self.shared_locked_targets.get(&key) {
            return Some(locked);
        }
        if let Some(arc) = self.relocating_arcs.get(&key) {
            let u = (self.elapsed_sec / self.duration_sec.max(1e-4)).clamp(0.0, 1.0);
            return Some(arc.eval(u));
        }
        None
    }
}

#[inline]
fn eval_cubic_bezier(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, u: f32) -> Vec3 {
    let om = 1.0 - u;
    let om2 = om * om;
    let u2 = u * u;
    p0 * (om2 * om) + p1 * (3.0 * om2 * u) + p2 * (3.0 * om * u2) + p3 * (u2 * u)
}

fn sanitize_vec3(v: Vec3) -> Vec3 {
    Vec3::new(
        if v.x.is_finite() { v.x } else { 0.0 },
        if v.y.is_finite() { v.y } else { 0.0 },
        if v.z.is_finite() { v.z } else { 0.0 },
    )
}

fn ellipsoid_push_vec(
    pt: Vec3,
    ell: &OrientedEllipsoid,
    margin: f32,
    fallback_chord: Vec3,
) -> Vec3 {
    let c = Vec3::from_array(ell.center);
    let q = Quat::from_array(ell.rotation).normalize();
    let ax = Vec3::new(
        (ell.radii[0] + margin).max(1e-4),
        (ell.radii[1] + margin).max(1e-4),
        (ell.radii[2] + margin).max(1e-4),
    );
    let local = q.inverse() * (pt - c);
    let scaled = Vec3::new(local.x / ax.x, local.y / ax.y, local.z / ax.z);
    let norm_sq = scaled.length_squared();
    if norm_sq >= 1.0 {
        return Vec3::ZERO;
    }
    let norm = norm_sq.sqrt();
    let dir_local = if norm > 1e-4 {
        scaled / norm
    } else {
        // Point sits near ellipsoid center: bypass laterally perpendicular to chord (preferring anterior/up).
        let chord_local = q.inverse() * fallback_chord;
        let lat = Vec3::Z.cross(chord_local);
        if lat.length_squared() > 1e-5 {
            lat.normalize()
        } else {
            Vec3::new(0.0, -1.0, 0.3).normalize()
        }
    };
    let surface_local = Vec3::new(dir_local.x * ax.x, dir_local.y * ax.y, dir_local.z * ax.z);
    q * (surface_local - local)
}

fn compute_clearance_push(
    pt: Vec3,
    obstacles: &[OrientedEllipsoid],
    ground_z: Option<f32>,
    limb_radius_m: f32,
    margin: f32,
    chord: Vec3,
) -> Vec3 {
    let mut cur = pt;
    for ell in obstacles {
        let push = ellipsoid_push_vec(cur, ell, margin, chord);
        cur += push;
        // Also verify exact capsule_vs_ellipsoid metric so numerical eccentricity never leaves > 0 mm pen.
        let cap = OrientedCapsule {
            start: cur.to_array(),
            end: cur.to_array(),
            radius: limb_radius_m,
        };
        let contact = capsule_vs_ellipsoid(&cap, ell);
        if contact.penetration_mm > 0.0 {
            let n = Vec3::from_array(contact.normal);
            cur += n * (contact.penetration_mm / 1000.0 + 0.002);
        }
    }
    if let Some(gz) = ground_z {
        if gz.is_finite() {
            let min_z = gz + limb_radius_m;
            if cur.z < min_z {
                cur.z = min_z;
            }
        }
    }
    cur - pt
}

fn project_point_clear(
    pt: Vec3,
    obstacles: &[OrientedEllipsoid],
    ground_z: Option<f32>,
    limb_radius_m: f32,
    chord: Vec3,
) -> Vec3 {
    let mut cur = pt;
    let margin = limb_radius_m + 0.004;
    for _ in 0..3 {
        let delta = compute_clearance_push(cur, obstacles, ground_z, limb_radius_m, margin, chord);
        if delta.length_squared() < 1e-10 {
            break;
        }
        cur += delta;
    }
    cur
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contact_partition_keeps_shared_pins_locked_relocates_changed_and_drops_removed() {
        let actor = EntityHandle::new(10, 1);
        let shared_pos = Vec3::new(0.25, -0.40, 1.15);
        let out = vec![
            TransitionPinEndpoint {
                actor,
                limb: LimbSlot::LeftHand,
                target_key: "RoleBone:partner:SKEL_Spine2:".to_string(),
                target_world: shared_pos,
                pole_world: Vec3::new(0.35, -0.10, 1.0),
                target_vel: Vec3::ZERO,
            },
            TransitionPinEndpoint {
                actor,
                limb: LimbSlot::RightHand,
                target_key: "RoleBone:partner:SKEL_Spine3:".to_string(),
                target_world: Vec3::new(-0.22, -0.45, 1.35),
                pole_world: Vec3::new(-0.35, -0.10, 1.2),
                target_vel: Vec3::ZERO,
            },
            TransitionPinEndpoint {
                actor,
                limb: LimbSlot::LeftFoot,
                target_key: "WorldOffset:::".to_string(),
                target_world: Vec3::new(0.18, 0.0, 0.05),
                pole_world: Vec3::new(0.18, -0.35, 0.45),
                target_vel: Vec3::ZERO,
            },
        ];
        let inc = vec![
            TransitionPinEndpoint {
                actor,
                limb: LimbSlot::LeftHand,
                target_key: "RoleBone:partner:SKEL_Spine2:".to_string(),
                target_world: shared_pos + Vec3::new(0.01, 0.0, 0.0),
                pole_world: Vec3::new(0.35, -0.10, 1.0),
                target_vel: Vec3::ZERO,
            },
            TransitionPinEndpoint {
                actor,
                limb: LimbSlot::RightHand,
                target_key: "RoleBone:partner:SKEL_Pelvis:".to_string(),
                target_world: Vec3::new(0.24, -0.45, 0.98),
                pole_world: Vec3::new(-0.35, -0.10, 1.0),
                target_vel: Vec3::ZERO,
            },
        ];

        let part = partition_transition_contacts(&out, &inc);
        assert_eq!(part.shared_locked.len(), 1);
        assert_eq!(part.shared_locked[0].limb, LimbSlot::LeftHand);
        assert_eq!(part.relocating.len(), 1);
        assert_eq!(part.relocating[0].1.limb, LimbSlot::RightHand);
        assert_eq!(part.released, vec![(actor, LimbSlot::LeftFoot)]);

        let active = ActiveAutoTransition::from_partition(&part, 0.30, &[], Some(0.0)).unwrap();
        let locked_eval = active
            .override_pin_target(actor, LimbSlot::LeftHand, shared_pos + Vec3::new(0.5, 0.0, 0.0))
            .unwrap();
        assert!((locked_eval - inc[0].target_world).length() < 1e-6);
    }

    #[test]
    fn swept_limb_arc_clears_partner_torso_ellipsoid_and_ground_with_zero_penetration() {
        let torso = OrientedEllipsoid {
            center: [0.0, -0.45, 1.15],
            rotation: [0.0, 0.0, 0.0, 1.0],
            radii: [0.18, 0.14, 0.32],
        };
        // Straight chord between (-0.30, -0.45, 1.10) and (+0.30, -0.45, 1.10) pierces the torso center!
        let start = Vec3::new(-0.30, -0.45, 1.10);
        let end = Vec3::new(0.30, -0.45, 1.10);
        let radius = 0.035;
        let ground_z = 0.0;

        let arc = synthesize_collision_free_limb_arc(
            start,
            end,
            Vec3::ZERO,
            Vec3::ZERO,
            0.35,
            &[torso],
            Some(ground_z),
            radius,
        );

        assert!((arc.eval(0.0) - start).length() < 1e-4);
        assert!((arc.eval(1.0) - end).length() < 1e-4);

        let steps = 64;
        let mut max_pen_mm = 0.0_f32;
        let mut max_mid_deflection = 0.0_f32;
        for i in 0..=steps {
            let u = i as f32 / steps as f32;
            let pt = arc.eval(u);
            assert!(pt.is_finite());
            assert!(pt.z >= ground_z + radius - 1e-4);
            let vel = arc.eval_vel(u);
            assert!(vel.is_finite());

            let cap = OrientedCapsule {
                start: pt.to_array(),
                end: pt.to_array(),
                radius,
            };
            let contact = capsule_vs_ellipsoid(&cap, &torso);
            max_pen_mm = max_pen_mm.max(contact.penetration_mm);
            let chord_pt = start.lerp(end, u);
            max_mid_deflection = max_mid_deflection.max((pt - chord_pt).length());
        }

        assert!(
            max_pen_mm == 0.0,
            "swept Bezier arc must avoid partner torso ellipsoid completely, got {max_pen_mm} mm"
        );
        assert!(
            max_mid_deflection > 0.15,
            "arc should deflect cleanly around ellipsoid, max_deflection={max_mid_deflection:.3} m"
        );
    }
}
