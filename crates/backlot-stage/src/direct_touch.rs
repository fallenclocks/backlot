//! Live physics-coupled Direct Touch manipulation, operational-space admittance ODE,
//! XPBD tether constraints (decoupled from RAGE `ADD_ROPE` visual rendering), and
//! bidirectional linear momentum transfer (Epic #26 / Tier 2B).

use std::collections::BTreeMap;

use backlot_bridge::EntityHandle;
use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Safe upper impulse clamp (N·s) preventing numeric explosions on malicious/extreme inputs.
pub const MAX_SAFE_IMPULSE_NS: f32 = 120.0;

/// Operational-space admittance ODE parameters for smooth, jitter-free Direct Touch grabbing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DirectTouchConfig {
    pub mass_kg: f32,
    pub stiffness_n_m: f32,
    pub damping_n_s_m: f32,
    pub restore_stiffness_n_m: f32,
    pub max_force_n: f32,
    pub max_speed_mps: f32,
    pub max_displacement_m: f32,
    pub euphoria_handoff_impulse_ns: f32,
}

impl Default for DirectTouchConfig {
    fn default() -> Self {
        Self {
            mass_kg: 1.2,
            stiffness_n_m: 180.0,
            damping_n_s_m: 28.0,
            restore_stiffness_n_m: 60.0,
            max_force_n: 220.0,
            max_speed_mps: 3.5,
            max_displacement_m: 0.45,
            euphoria_handoff_impulse_ns: 18.0,
        }
    }
}

/// Per-bone interactive grab/impulse handle inside [`DirectTouchAdmittanceSolver`].
#[derive(Debug, Clone, PartialEq)]
pub struct DirectTouchGrab {
    pub actor: EntityHandle,
    pub bone_id: u16,
    pub target_world: Vec3,
    pub stiffness_scale: f32,
    pub active: bool,
    pub solved_pos: Vec3,
    pub solved_vel: Vec3,
    pub pending_impulse_ns: Vec3,
    pub initialized: bool,
}

/// Output produced by [`DirectTouchAdmittanceSolver::step`] for one active/settling bone handle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectTouchAdmittanceOutput {
    pub actor: EntityHandle,
    pub bone_id: u16,
    pub solved_pos: Vec3,
    pub solved_vel: Vec3,
    pub applied_force_n: Vec3,
    pub impulse_ns: f32,
    pub euphoria_handoff: bool,
    pub weight: f32,
}

/// Symplectic operational-space admittance/impedance ODE solver driving Direct Touch effectors
/// with bounded forces, velocities, and clean NM handoff thresholding.
#[derive(Debug, Clone, Default)]
pub struct DirectTouchAdmittanceSolver {
    config: DirectTouchConfig,
    handles: BTreeMap<(EntityHandle, u16), DirectTouchGrab>,
}

impl DirectTouchAdmittanceSolver {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_config(config: DirectTouchConfig) -> Self {
        Self {
            config,
            handles: BTreeMap::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }

    pub fn len(&self) -> usize {
        self.handles.len()
    }

    pub fn clear(&mut self) {
        self.handles.clear();
    }

    /// Activate or update a spring-grab target on `(actor, bone_id)` in world space.
    pub fn set_grab(
        &mut self,
        actor: EntityHandle,
        bone_id: u16,
        target_world: Vec3,
        stiffness_scale: f32,
    ) {
        let safe_target = sanitize_vec3(target_world, Vec3::ZERO);
        let safe_scale = if stiffness_scale.is_finite() {
            stiffness_scale.clamp(0.1, 4.0)
        } else {
            1.0
        };
        self.handles
            .entry((actor, bone_id))
            .and_modify(|h| {
                h.target_world = safe_target;
                h.stiffness_scale = safe_scale;
                h.active = true;
            })
            .or_insert_with(|| DirectTouchGrab {
                actor,
                bone_id,
                target_world: safe_target,
                stiffness_scale: safe_scale,
                active: true,
                solved_pos: safe_target,
                solved_vel: Vec3::ZERO,
                pending_impulse_ns: Vec3::ZERO,
                initialized: false,
            });
    }

    /// Release an active grab so the bone smoothly settles back to its animation/rest pose.
    pub fn release_grab(&mut self, actor: EntityHandle, bone_id: u16) -> bool {
        if let Some(h) = self.handles.get_mut(&(actor, bone_id)) {
            h.active = false;
            true
        } else {
            false
        }
    }

    /// Inject a one-shot linear impulse (N·s) onto `(actor, bone_id)`.
    pub fn inject_impulse(&mut self, actor: EntityHandle, bone_id: u16, impulse_ns: Vec3) -> bool {
        let safe_imp = clamp_vec3_len(sanitize_vec3(impulse_ns, Vec3::ZERO), MAX_SAFE_IMPULSE_NS);
        if safe_imp.length_squared() <= 1e-10 {
            return false;
        }
        let h = self
            .handles
            .entry((actor, bone_id))
            .or_insert_with(|| DirectTouchGrab {
                actor,
                bone_id,
                target_world: Vec3::ZERO,
                stiffness_scale: 1.0,
                active: false,
                solved_pos: Vec3::ZERO,
                solved_vel: Vec3::ZERO,
                pending_impulse_ns: Vec3::ZERO,
                initialized: false,
            });
        h.pending_impulse_ns = clamp_vec3_len(h.pending_impulse_ns + safe_imp, MAX_SAFE_IMPULSE_NS);
        true
    }

    /// Advance all active/settling handles by `dt` seconds and return updated world targets.
    pub fn step(
        &mut self,
        rest_positions: &BTreeMap<(EntityHandle, u16), Vec3>,
        dt: f32,
    ) -> Vec<DirectTouchAdmittanceOutput> {
        let safe_dt = if dt.is_finite() && dt > 1e-5 {
            dt.min(0.1)
        } else {
            1.0 / 60.0
        };
        let mass = sanitize_pos(self.config.mass_kg, 1.2).max(0.1);
        let stiff = sanitize_pos(self.config.stiffness_n_m, 180.0);
        let damp = sanitize_pos(self.config.damping_n_s_m, 28.0);
        let restore = sanitize_pos(self.config.restore_stiffness_n_m, 60.0);
        let max_force = sanitize_pos(self.config.max_force_n, 220.0).max(1.0);
        let max_speed = sanitize_pos(self.config.max_speed_mps, 3.5).max(0.1);
        let max_disp = sanitize_pos(self.config.max_displacement_m, 0.45).max(0.01);
        let euphoria_thresh = sanitize_pos(self.config.euphoria_handoff_impulse_ns, 18.0);

        let mut outputs = Vec::with_capacity(self.handles.len());
        let mut to_prune = Vec::new();

        for (&key, h) in self.handles.iter_mut() {
            let rest_pos = rest_positions
                .get(&key)
                .copied()
                .filter(|v| v.is_finite())
                .unwrap_or_else(|| sanitize_vec3(h.target_world, Vec3::ZERO));
            if !h.initialized {
                h.solved_pos = rest_pos;
                h.solved_vel = Vec3::ZERO;
                h.initialized = true;
            }

            let grab_force = if h.active {
                let raw_grab = (h.target_world - h.solved_pos) * (stiff * h.stiffness_scale);
                clamp_vec3_len(raw_grab, max_force)
            } else {
                Vec3::ZERO
            };
            let restore_gain = if h.active { restore * 0.35 } else { restore };
            let restore_force = (rest_pos - h.solved_pos) * restore_gain;
            let damp_force = -h.solved_vel * damp;
            let applied_force = clamp_vec3_len(grab_force + restore_force + damp_force, max_force * 1.5);

            let pending_imp = std::mem::replace(&mut h.pending_impulse_ns, Vec3::ZERO);
            let pending_imp_mag = pending_imp.length();

            let accel = applied_force / mass;
            let next_vel = h.solved_vel + accel * safe_dt + pending_imp / mass;
            h.solved_vel = clamp_vec3_len(sanitize_vec3(next_vel, Vec3::ZERO), max_speed);

            let next_offset = (h.solved_pos + h.solved_vel * safe_dt) - rest_pos;
            let next_offset_len = next_offset.length();
            if next_offset_len > max_disp && next_offset_len > 1e-6 {
                let outward_dir = next_offset / next_offset_len;
                h.solved_pos = rest_pos + outward_dir * max_disp;
                let radial_v = h.solved_vel.dot(outward_dir);
                if radial_v > 0.0 {
                    h.solved_vel -= outward_dir * radial_v;
                }
            } else {
                h.solved_pos = rest_pos + next_offset;
            }

            let offset_after = (h.solved_pos - rest_pos).length();
            let impulse_ns = applied_force.length() * safe_dt + pending_imp_mag;
            let euphoria_handoff = impulse_ns > euphoria_thresh;

            if !h.active && offset_after < 1e-3 && h.solved_vel.length() < 1e-2 {
                to_prune.push(key);
                continue;
            }

            let weight = if h.active {
                1.0
            } else {
                (offset_after / 0.05).clamp(0.05, 1.0)
            };

            outputs.push(DirectTouchAdmittanceOutput {
                actor: h.actor,
                bone_id: h.bone_id,
                solved_pos: h.solved_pos,
                solved_vel: h.solved_vel,
                applied_force_n: applied_force,
                impulse_ns,
                euphoria_handoff,
                weight,
            });
        }

        for key in to_prune {
            self.handles.remove(&key);
        }

        outputs
    }
}

/// Endpoint for an [`XpbdTetherConstraint`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum TetherEndpoint {
    /// Fixed anchor in world space (e.g., tree trunk, pipe, hitching post) with infinite mass (`inv_mass == 0`).
    WorldPoint(Vec3),
    /// Dynamic actor skeleton bone tracked in `bone_positions` with finite `inv_mass` (`1 / eff_mass_kg`).
    ActorBone {
        actor: EntityHandle,
        bone_id: u16,
        inv_mass: f32,
    },
}

impl TetherEndpoint {
    /// Construct a fixed world anchor from `[x, y, z]`.
    #[inline]
    pub const fn world_point(xyz: [f32; 3]) -> Self {
        Self::WorldPoint(Vec3::new(xyz[0], xyz[1], xyz[2]))
    }
}

/// XPBD distance tether constraint solved inside Backlot (decoupled from RAGE `ADD_ROPE` visual slot limits).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct XpbdTetherConstraint {
    pub id: u64,
    pub endpoint_a: TetherEndpoint,
    pub endpoint_b: TetherEndpoint,
    pub max_length_m: f32,
    pub compliance: f32,
    pub unilateral_slack: bool,
    pub visual_rope_slot: Option<u32>,
}

/// Telemetry output per tether after [`solve_xpbd_tethers`], driving both effectors and synced native rope visuals.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TetherSolveTelemetry {
    pub id: u64,
    pub point_a: Vec3,
    pub point_b: Vec3,
    pub distance_m: f32,
    pub taut: bool,
    pub tension_n: f32,
    pub visual_rope_slot: Option<u32>,
}

/// Solve bilateral or unilateral-slack XPBD distance tethers over `bone_positions` in Gauss-Seidel passes.
pub fn solve_xpbd_tethers(
    tethers: &[XpbdTetherConstraint],
    bone_positions: &mut BTreeMap<(EntityHandle, u16), Vec3>,
    dt: f32,
    iterations: usize,
) -> Vec<TetherSolveTelemetry> {
    if tethers.is_empty() {
        return Vec::new();
    }
    let safe_dt = if dt.is_finite() && dt > 1e-5 {
        dt.min(0.1)
    } else {
        1.0 / 60.0
    };
    let dt2 = safe_dt * safe_dt;
    let iters = iterations.clamp(1, 16);
    let mut lambdas = vec![0.0_f32; tethers.len()];
    let mut taut_flags = vec![false; tethers.len()];

    for _ in 0..iters {
        for (idx, t) in tethers.iter().enumerate() {
            let max_len = if t.max_length_m.is_finite() {
                t.max_length_m.max(0.0)
            } else {
                0.0
            };
            let comp = if t.compliance.is_finite() {
                t.compliance.max(0.0)
            } else {
                0.0
            };
            let alpha_tilde = comp / dt2;

            let (pa, wa) = read_endpoint(t.endpoint_a, bone_positions);
            let (pb, wb) = read_endpoint(t.endpoint_b, bone_positions);
            let w_sum = wa + wb;
            if w_sum <= 1e-8 {
                continue;
            }
            let diff = pb - pa;
            let dist = diff.length();
            if !dist.is_finite() || dist <= 1e-6 {
                continue;
            }
            let violation = dist - max_len;
            if t.unilateral_slack && violation <= 0.0 {
                continue;
            }
            taut_flags[idx] = true;
            let dir = diff / dist;
            let dl = -(violation + alpha_tilde * lambdas[idx]) / (w_sum + alpha_tilde);
            lambdas[idx] += dl;

            if wa > 0.0 {
                write_endpoint(t.endpoint_a, bone_positions, pa - dir * (wa * dl));
            }
            if wb > 0.0 {
                write_endpoint(t.endpoint_b, bone_positions, pb + dir * (wb * dl));
            }
        }
    }

    tethers
        .iter()
        .enumerate()
        .map(|(idx, t)| {
            let (pa, _) = read_endpoint(t.endpoint_a, bone_positions);
            let (pb, _) = read_endpoint(t.endpoint_b, bone_positions);
            let dist = (pb - pa).length();
            TetherSolveTelemetry {
                id: t.id,
                point_a: pa,
                point_b: pb,
                distance_m: if dist.is_finite() { dist } else { 0.0 },
                taut: taut_flags[idx],
                tension_n: (lambdas[idx].abs() / dt2).clamp(0.0, 2000.0),
                visual_rope_slot: t.visual_rope_slot,
            }
        })
        .collect()
}

fn read_endpoint(
    ep: TetherEndpoint,
    bone_positions: &BTreeMap<(EntityHandle, u16), Vec3>,
) -> (Vec3, f32) {
    match ep {
        TetherEndpoint::WorldPoint(p) => (sanitize_vec3(p, Vec3::ZERO), 0.0),
        TetherEndpoint::ActorBone {
            actor,
            bone_id,
            inv_mass,
        } => {
            let p = bone_positions
                .get(&(actor, bone_id))
                .copied()
                .filter(|v| v.is_finite())
                .unwrap_or(Vec3::ZERO);
            let w = if inv_mass.is_finite() && inv_mass > 0.0 {
                inv_mass.clamp(0.0, 100.0)
            } else {
                0.0
            };
            (p, w)
        }
    }
}

fn write_endpoint(
    ep: TetherEndpoint,
    bone_positions: &mut BTreeMap<(EntityHandle, u16), Vec3>,
    pos: Vec3,
) {
    if let TetherEndpoint::ActorBone { actor, bone_id, .. } = ep {
        bone_positions.insert((actor, bone_id), sanitize_vec3(pos, Vec3::ZERO));
    }
}

/// Input contact pair for [`compute_bidirectional_momentum_impulse`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MomentumTransferInput {
    pub source_vel: Vec3,
    pub target_vel: Vec3,
    /// Unit contact normal pointing from `source` toward `target`.
    pub contact_normal: Vec3,
    pub source_eff_mass_kg: f32,
    pub target_eff_mass_kg: f32,
    pub restitution: f32,
}

/// Conserved bidirectional normal impulse and post-collision delta velocities.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BidirectionalMomentumOutput {
    pub impulse_ns: f32,
    pub delta_v_source: Vec3,
    pub delta_v_target: Vec3,
    pub triggers_euphoria_handoff: bool,
}

/// Compute normal impact impulse `j` strictly for approaching contacts, conserving linear
/// momentum (`m_a * dv_a + m_b * dv_b == 0`) with bounded safety clamping.
pub fn compute_bidirectional_momentum_impulse(
    input: &MomentumTransferInput,
    euphoria_threshold_ns: f32,
) -> BidirectionalMomentumOutput {
    let n = input.contact_normal;
    if !n.is_finite() || n.length_squared() <= 1e-8 {
        return BidirectionalMomentumOutput::default();
    }
    let unit_n = n.normalize();
    let v_a = sanitize_vec3(input.source_vel, Vec3::ZERO);
    let v_b = sanitize_vec3(input.target_vel, Vec3::ZERO);
    let m_a = sanitize_pos(input.source_eff_mass_kg, 10.0).max(0.05);
    let m_b = sanitize_pos(input.target_eff_mass_kg, 10.0).max(0.05);
    let e = if input.restitution.is_finite() {
        input.restitution.clamp(0.0, 1.0)
    } else {
        0.0
    };

    // Positive closing speed when source moves along +normal faster than target.
    let v_closing = (v_a - v_b).dot(unit_n);
    if !v_closing.is_finite() || v_closing <= 0.0 {
        return BidirectionalMomentumOutput::default();
    }

    let inv_mass_sum = 1.0 / m_a + 1.0 / m_b;
    let raw_j = ((1.0 + e) * v_closing) / inv_mass_sum;
    let j = raw_j.clamp(0.0, MAX_SAFE_IMPULSE_NS);

    let dv_source = -unit_n * (j / m_a);
    let dv_target = unit_n * (j / m_b);
    let thresh = sanitize_pos(euphoria_threshold_ns, 18.0);

    BidirectionalMomentumOutput {
        impulse_ns: j,
        delta_v_source: dv_source,
        delta_v_target: dv_target,
        triggers_euphoria_handoff: j > thresh,
    }
}

#[inline]
fn sanitize_pos(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        fallback
    }
}

#[inline]
fn sanitize_vec3(v: Vec3, fallback: Vec3) -> Vec3 {
    Vec3::new(
        if v.x.is_finite() { v.x } else { fallback.x },
        if v.y.is_finite() { v.y } else { fallback.y },
        if v.z.is_finite() { v.z } else { fallback.z },
    )
}

#[inline]
fn clamp_vec3_len(v: Vec3, max_len: f32) -> Vec3 {
    let len_sq = v.length_squared();
    if !len_sq.is_finite() {
        return Vec3::ZERO;
    }
    if len_sq > max_len * max_len && len_sq > 1e-12 {
        v * (max_len / len_sq.sqrt())
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_touch_admittance_tracks_smoothly_clamps_extremes_and_recovers_on_release() {
        let mut solver = DirectTouchAdmittanceSolver::new();
        let actor = EntityHandle::new(7, 1);
        let hand_id = 18905;
        let rest_pos = Vec3::new(0.20, -0.25, 1.05);
        let mut rests = BTreeMap::new();
        rests.insert((actor, hand_id), rest_pos);

        // 1) Normal smooth spring pull to +1.0m away -> clamped to max_displacement_m (0.45m) smoothly.
        solver.set_grab(actor, hand_id, rest_pos + Vec3::new(1.0, 0.0, 0.0), 1.0);
        let mut last_out = None;
        for _ in 0..90 {
            let outs = solver.step(&rests, 1.0 / 60.0);
            assert_eq!(outs.len(), 1);
            assert!(outs[0].solved_pos.is_finite());
            assert!(outs[0].solved_vel.length() <= 3.5 + 1e-4);
            assert!((outs[0].solved_pos - rest_pos).length() <= 0.45 + 1e-4);
            assert!(!outs[0].euphoria_handoff);
            last_out = Some(outs[0]);
        }
        let held = last_out.unwrap();
        assert!((held.solved_pos - rest_pos).x > 0.25);

        // 2) Heavy impulse triggers euphoria_handoff ONLY above threshold (18 N·s).
        solver.inject_impulse(actor, hand_id, Vec3::new(30.0, 0.0, 0.0));
        let shock = solver.step(&rests, 1.0 / 60.0);
        assert!(shock[0].euphoria_handoff);

        // 3) Releasing grab smoothly damps back to rest_pos and prunes handle cleanly.
        assert!(solver.release_grab(actor, hand_id));
        for _ in 0..180 {
            let _ = solver.step(&rests, 1.0 / 60.0);
        }
        assert!(solver.is_empty(), "released handle must settle to rest and self-prune");
    }

    #[test]
    fn xpbd_tether_allows_slack_pulls_taut_to_world_anchor_and_preserves_two_body_mass_ratio() {
        let actor_a = EntityHandle::new(1, 1);
        let actor_b = EntityHandle::new(2, 1);
        let wrist_l = 18905;
        let tree_anchor = Vec3::new(0.0, 0.0, 1.2);

        let tether = XpbdTetherConstraint {
            id: 1,
            endpoint_a: TetherEndpoint::WorldPoint(tree_anchor),
            endpoint_b: TetherEndpoint::ActorBone {
                actor: actor_a,
                bone_id: wrist_l,
                inv_mass: 1.0,
            },
            max_length_m: 0.40,
            compliance: 0.0,
            unilateral_slack: true,
            visual_rope_slot: Some(3),
        };

        // Slack: dist = 0.25 <= 0.40 => 0 correction, taut = false.
        let mut bones = BTreeMap::new();
        bones.insert((actor_a, wrist_l), Vec3::new(0.25, 0.0, 1.2));
        let tel_slack = solve_xpbd_tethers(&[tether], &mut bones, 1.0 / 60.0, 4);
        assert!(!tel_slack[0].taut);
        assert!((bones[&(actor_a, wrist_l)] - Vec3::new(0.25, 0.0, 1.2)).length() < 1e-6);

        // Taut: wrist pulled out to 0.90m from tree => pulled back cleanly to <= 0.401m!
        bones.insert((actor_a, wrist_l), Vec3::new(0.90, 0.0, 1.2));
        let tel_taut = solve_xpbd_tethers(&[tether], &mut bones, 1.0 / 60.0, 6);
        assert!(tel_taut[0].taut);
        assert!(tel_taut[0].distance_m <= 0.401);
        assert!(tel_taut[0].tension_n > 0.0);
        assert_eq!(tel_taut[0].visual_rope_slot, Some(3));

        // Two-body tether with m_a = 1 (w=1), m_b = 3 (w=1/3): displacement ratio is 3:1!
        let paired = XpbdTetherConstraint {
            id: 2,
            endpoint_a: TetherEndpoint::ActorBone {
                actor: actor_a,
                bone_id: wrist_l,
                inv_mass: 1.0,
            },
            endpoint_b: TetherEndpoint::ActorBone {
                actor: actor_b,
                bone_id: wrist_l,
                inv_mass: 1.0 / 3.0,
            },
            max_length_m: 0.20,
            compliance: 0.0,
            unilateral_slack: true,
            visual_rope_slot: None,
        };
        let p0_a = Vec3::ZERO;
        let p0_b = Vec3::new(1.0, 0.0, 0.0);
        bones.insert((actor_a, wrist_l), p0_a);
        bones.insert((actor_b, wrist_l), p0_b);
        let _ = solve_xpbd_tethers(&[paired], &mut bones, 1.0 / 60.0, 6);
        let move_a = (bones[&(actor_a, wrist_l)] - p0_a).length();
        let move_b = (bones[&(actor_b, wrist_l)] - p0_b).length();
        assert!(((move_a / move_b) - 3.0).abs() < 1e-3);
    }

    #[test]
    fn bidirectional_momentum_transfer_conserves_momentum_and_ignores_separating_contacts() {
        let sep = compute_bidirectional_momentum_impulse(
            &MomentumTransferInput {
                source_vel: Vec3::new(0.0, -0.5, 0.0),
                target_vel: Vec3::new(0.0, 0.8, 0.0),
                contact_normal: Vec3::Y,
                source_eff_mass_kg: 12.0,
                target_eff_mass_kg: 8.0,
                restitution: 0.3,
            },
            18.0,
        );
        assert_eq!(sep.impulse_ns, 0.0);
        assert_eq!(sep.delta_v_source, Vec3::ZERO);

        let m_a = 18.0_f32;
        let m_b = 12.0_f32;
        let hit = compute_bidirectional_momentum_impulse(
            &MomentumTransferInput {
                source_vel: Vec3::new(0.0, 3.0, 0.0),
                target_vel: Vec3::new(0.0, -0.5, 0.0),
                contact_normal: Vec3::Y,
                source_eff_mass_kg: m_a,
                target_eff_mass_kg: m_b,
                restitution: 0.25,
            },
            18.0,
        );
        assert!(hit.impulse_ns > 18.0);
        assert!(hit.triggers_euphoria_handoff);
        let total_dp = hit.delta_v_source * m_a + hit.delta_v_target * m_b;
        assert!(
            total_dp.length() < 1e-4,
            "linear momentum must cancel identically: dp={total_dp:?}"
        );
    }
}
