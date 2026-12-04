//! Framerate-independent second-order spring bone dynamics and procedural breathing.
//!
//! Uses `z_up_rh` coordinates (`-Y` forward, `+Z` up, `+X` left, `-X` right).

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};

use backlot_bridge::bones::{bone_parent_id, resolve_bone_id, SKEL_HEAD, SKEL_SPINE2, SKEL_SPINE3};
use backlot_bridge::types::{BonePoseOverride, TransformPod};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::body_proxy::{
    capsule_vs_capsule, capsule_vs_ellipsoid, ActorBodyVolume, OrientedCapsule,
};

const TELEPORT_RESET_DIST_M: f32 = 0.5;
const MAX_DELAYED_IMPULSES: usize = 64;

const fn default_freq_hz() -> f32 {
    4.0
}

const fn default_damping() -> f32 {
    0.55
}

const fn default_max_offset_mm() -> f32 {
    25.0
}

const fn default_max_rot_deg() -> f32 {
    18.0
}

const fn default_squash_freq_hz() -> f32 {
    5.0
}

const fn default_squash_damping() -> f32 {
    0.30
}

/// Authoring specification for a single secondary-motion spring bone channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpringBoneSpec {
    pub id: String,
    pub bone: String,
    /// Optional scene role slot (`"initiator"`, `"target"`, `"receiver"`, etc.).
    /// When set, this spring channel applies strictly to the matching role so actors
    /// never clobber each other's secondary motion.
    #[serde(default)]
    pub target_role: Option<String>,
    #[serde(default = "default_freq_hz")]
    pub freq_hz: f32,
    #[serde(default = "default_damping")]
    pub damping: f32,
    #[serde(default)]
    pub response: f32,
    #[serde(default = "default_max_offset_mm")]
    pub max_offset_mm: f32,
    #[serde(default = "default_max_rot_deg")]
    pub max_rot_deg: f32,
    #[serde(default)]
    pub gravity_bias: [f32; 3],
    /// When `true`, replaces the hard radial sphere clamp with smooth asymptotic `tanh`
    /// compression `max_offset_m * (len / max_offset_m).tanh()` while damping outward
    /// velocity above `0.85 * max_offset_m`.
    #[serde(default)]
    pub soft_clamp: bool,
    /// Secondary 1-DoF volume-preserving anisotropic squash-and-stretch strength (`0.0..=0.6`).
    /// When `<= 1e-4`, `BonePoseOverride.local_scale` remains `None`.
    #[serde(default)]
    pub squash_strength: f32,
    /// Natural frequency (Hz) of the secondary volume-preserving squash oscillator.
    #[serde(default = "default_squash_freq_hz")]
    pub squash_freq_hz: f32,
    /// Damping ratio of the secondary volume-preserving squash oscillator.
    #[serde(default = "default_squash_damping")]
    pub squash_damping: f32,
    /// Optional partner bone name, `@role:*` token, or channel `id` for bilateral/paired coupling.
    #[serde(default)]
    pub coupled_with: Option<String>,
    /// Coupling gain (`0.0..=1.0`) transferring displacement/velocity energy with `coupled_with`.
    #[serde(default)]
    pub coupling_strength: f32,
    /// When `true`, modulates effective damping ratio continuously via
    /// [`crate::subtle_contact::adaptive_damping_ratio`] blended with `damping`.
    #[serde(default)]
    pub adaptive_damping: bool,
}

impl Default for SpringBoneSpec {
    fn default() -> Self {
        Self {
            id: String::new(),
            bone: String::new(),
            target_role: None,
            freq_hz: default_freq_hz(),
            damping: default_damping(),
            response: 0.0,
            max_offset_mm: default_max_offset_mm(),
            max_rot_deg: default_max_rot_deg(),
            gravity_bias: [0.0; 3],
            soft_clamp: false,
            squash_strength: 0.0,
            squash_freq_hz: default_squash_freq_hz(),
            squash_damping: default_squash_damping(),
            coupled_with: None,
            coupling_strength: 0.0,
            adaptive_damping: false,
        }
    }
}

impl SpringBoneSpec {
    /// Returns `true` when this spring channel applies to `role`:
    /// - Unscoped channels (`target_role == None`) match every role.
    /// - Scoped channels (`target_role == Some(req)`) match strictly when `role == Some(req)`.
    pub fn matches_role(&self, role: Option<&str>) -> bool {
        match self.target_role.as_deref() {
            Some(required) => role == Some(required),
            None => true,
        }
    }
}

/// Per-bone dynamic state for second-order spring simulation.
#[derive(Debug, Clone, Default)]
pub struct SpringBoneChannelState {
    /// Displacement in meters.
    pub y: Vec3,
    /// World-space velocity in m/s.
    pub yd: Vec3,
    /// Previous target/parent world position in meters.
    pub prev_x: Option<Vec3>,
    /// Previous parent world velocity in m/s (for acceleration-driven response with zero
    /// steady-state constant-velocity drift).
    pub prev_parent_vel: Option<Vec3>,
    /// Secondary 1-DoF volume-preserving squash-and-stretch strain (`0.0` at rest).
    pub squash: f32,
    /// Rate of change of `squash` (`1/s`).
    pub squash_vel: f32,
}

#[derive(Debug, Clone, Copy)]
struct DelayedImpulse {
    bone_id: u16,
    remaining_sec: f32,
    impulse: Vec3,
}

/// Per-actor runtime evaluating second-order spring bones into `BonePoseOverride`s.
#[derive(Debug, Clone)]
pub struct ActorSpringBoneRuntime {
    states: BTreeMap<u16, SpringBoneChannelState>,
    delayed_impulses: Vec<DelayedImpulse>,
    pub scale: f32,
}

impl Default for ActorSpringBoneRuntime {
    fn default() -> Self {
        Self {
            states: BTreeMap::new(),
            delayed_impulses: Vec::new(),
            scale: 1.0,
        }
    }
}

impl ActorSpringBoneRuntime {
    /// Create a new spring-bone runtime with `scale = 1.0`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all accumulated per-bone spring states and pending delayed impulses.
    pub fn reset(&mut self) {
        self.states.clear();
        self.delayed_impulses.clear();
    }

    /// Queue a delayed impact wave impulse to fire on `bone_id` after `delay_sec` seconds.
    ///
    /// Non-finite inputs are ignored, negative delays clamp to `0.0`, and queue capacity is
    /// strictly bounded at `64` entries.
    pub fn push_delayed_impulse(&mut self, bone_id: u16, delay_sec: f32, impulse: Vec3) {
        if !delay_sec.is_finite() || !impulse.is_finite() {
            return;
        }
        if self.delayed_impulses.len() >= MAX_DELAYED_IMPULSES {
            self.delayed_impulses.remove(0);
        }
        self.delayed_impulses.push(DelayedImpulse {
            bone_id,
            remaining_sec: delay_sec.max(0.0),
            impulse,
        });
    }

    /// Number of queued delayed impact impulses waiting to fire.
    pub fn pending_delayed_impulse_count(&self) -> usize {
        self.delayed_impulses.len()
    }

    /// Inspect the current channel state for a given bone ID, if initialized.
    pub fn channel_state(&self, bone_id: u16) -> Option<&SpringBoneChannelState> {
        self.states.get(&bone_id)
    }

    /// Advance all configured spring bone channels by `dt` seconds and return
    /// clamped local `BonePoseOverride`s.
    pub fn step(
        &mut self,
        specs: &[SpringBoneSpec],
        parent_world_poses: &[(u16, TransformPod)],
        collision_impulses: &[(u16, Vec3)],
        dt: f32,
    ) -> Vec<BonePoseOverride> {
        if !self.scale.is_finite() || self.scale <= 1e-4 {
            return Vec::new();
        }
        if !dt.is_finite() || dt <= 0.0 {
            return Vec::new();
        }

        let effective_scale = self.scale.max(0.0);

        let mut pose_map: BTreeMap<u16, TransformPod> = BTreeMap::new();
        for &(bone_id, pod) in parent_world_poses {
            pose_map.insert(bone_id, pod);
        }

        let mut impulse_map: BTreeMap<u16, Vec3> = BTreeMap::new();
        for &(bone_id, impulse) in collision_impulses {
            if impulse.is_finite() {
                *impulse_map.entry(bone_id).or_insert(Vec3::ZERO) += impulse;
            }
        }
        self.delayed_impulses.retain_mut(|entry| {
            entry.remaining_sec -= dt;
            if !entry.remaining_sec.is_finite() {
                return false;
            }
            if entry.remaining_sec <= 1e-6 {
                if entry.impulse.is_finite() {
                    *impulse_map.entry(entry.bone_id).or_insert(Vec3::ZERO) += entry.impulse;
                }
                false
            } else {
                true
            }
        });

        // Pre-step snapshot of `(y, v_rel)` so bilateral/paired coupling is completely
        // symmetric and independent of channel ordering in `specs`.
        let pre_step_snapshot: BTreeMap<u16, (Vec3, Vec3)> = self
            .states
            .iter()
            .map(|(&id, st)| {
                let y = if st.y.is_finite() { st.y } else { Vec3::ZERO };
                let yd = if st.yd.is_finite() { st.yd } else { Vec3::ZERO };
                let prev_pv = st
                    .prev_parent_vel
                    .filter(|v| v.is_finite())
                    .unwrap_or(Vec3::ZERO);
                let v_rel = yd - prev_pv;
                (
                    id,
                    (y, if v_rel.is_finite() { v_rel } else { Vec3::ZERO }),
                )
            })
            .collect();

        let mut overrides = Vec::with_capacity(specs.len());

        for spec in specs {
            let bone_id = resolve_bone_id(&spec.bone);
            let is_facial_bone = crate::facial::is_facial_bone_name(&spec.bone);
            let parent_pod = pose_map
                .get(&bone_id)
                .copied()
                .or_else(|| is_facial_bone.then(|| pose_map.get(&SKEL_HEAD).copied()).flatten())
                .unwrap_or(TransformPod::IDENTITY);

            let raw_pos = parent_pod.position_vec3();
            let x_curr = if raw_pos.is_finite() {
                raw_pos
            } else {
                Vec3::ZERO
            };
            // Express local offsets in the parent bone's frame when present in `pose_map`,
            // anchoring facial soft-tissue channels to `SKEL_Head` when individual facial bones
            // are not included in the coarse world-bone snapshot.
            let q_parent_world = bone_parent_id(bone_id)
                .and_then(|pid| pose_map.get(&pid))
                .map(|p| p.rotation_quat())
                .or_else(|| {
                    is_facial_bone
                        .then(|| pose_map.get(&SKEL_HEAD).map(|p| p.rotation_quat()))
                        .flatten()
                })
                .unwrap_or_else(|| parent_pod.rotation_quat());

            let state = self.states.entry(bone_id).or_default();
            if !state.y.is_finite() {
                state.y = Vec3::ZERO;
            }
            if !state.yd.is_finite() {
                state.yd = Vec3::ZERO;
            }
            if !state.squash.is_finite() {
                state.squash = 0.0;
            }
            if !state.squash_vel.is_finite() {
                state.squash_vel = 0.0;
            }

            let (dx, parent_vel, teleported) = match state.prev_x {
                Some(prev) if prev.is_finite() => {
                    let delta = x_curr - prev;
                    if !delta.is_finite()
                        || delta.length_squared() > TELEPORT_RESET_DIST_M * TELEPORT_RESET_DIST_M
                    {
                        (Vec3::ZERO, Vec3::ZERO, true)
                    } else {
                        (delta, delta / dt, false)
                    }
                }
                _ => (Vec3::ZERO, Vec3::ZERO, false),
            };
            state.prev_x = Some(x_curr);

            let parent_accel = if teleported {
                state.y = Vec3::ZERO;
                state.yd = Vec3::ZERO;
                state.squash = 0.0;
                state.squash_vel = 0.0;
                state.prev_parent_vel = None;
                Vec3::ZERO
            } else {
                let acc = match state.prev_parent_vel {
                    Some(prev_v) if prev_v.is_finite() => (parent_vel - prev_v) / dt,
                    _ => Vec3::ZERO,
                };
                state.prev_parent_vel = Some(parent_vel);
                if acc.is_finite() { acc } else { Vec3::ZERO }
            };

            let incoming_impulse = if teleported {
                Vec3::ZERO
            } else {
                impulse_map.get(&bone_id).copied().unwrap_or(Vec3::ZERO)
            };
            state.yd += incoming_impulse;

            let f = sanitize_pos(spec.freq_hz, default_freq_hz()).max(0.1);
            // Evaluate adaptive damping from phase-space mechanical speed `sqrt(|v_rel|^2 + (ω|y|)^2)`
            // so fast impacts keep their lively elastic bounce across turnaround apexes (where `v = 0`
            // while elastic energy is maximal) and transition smoothly into heavy settling damping as
            // oscillation energy decays below the slow-drift threshold.
            let phase_speed = (state.yd - parent_vel)
                .length()
                .hypot(TAU * f * state.y.length());
            let zeta = effective_damping_ratio(spec.damping, spec.adaptive_damping, phase_speed);
            let r = if spec.response.is_finite() {
                spec.response
            } else {
                0.0
            };

            let coupling_strength = if spec.coupling_strength.is_finite() {
                spec.coupling_strength.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let partner_coupling = if !teleported && coupling_strength > 1e-4 {
                spec.coupled_with.as_deref().and_then(|partner_str| {
                    let (partner_id, partner_bone_name) = resolve_partner_bone(specs, partner_str);
                    if partner_id == bone_id {
                        return None;
                    }
                    pre_step_snapshot.get(&partner_id).map(|&(p_y, p_v_rel)| {
                        let bilateral = is_bilateral_pair(&spec.bone, partner_bone_name)
                            || is_bilateral_pair(&spec.id, partner_str);
                        if bilateral {
                            let inv_q = q_parent_world.inverse();
                            let mut loc_y = inv_q * p_y;
                            let mut loc_v = inv_q * p_v_rel;
                            loc_y.x = -loc_y.x;
                            loc_v.x = -loc_v.x;
                            (q_parent_world * loc_y, q_parent_world * loc_v)
                        } else {
                            (p_y, p_v_rel)
                        }
                    })
                })
            } else {
                None
            };

            let kappa = if partner_coupling.is_some() {
                0.40 * coupling_strength
            } else {
                0.0
            };
            let couple_factor = 1.0 + 2.0 * kappa;

            let two_pi_f = TAU * f;
            let k1 = zeta / (PI * f);
            let k2 = 1.0 / (two_pi_f * two_pi_f);
            let k2_stable = k2
                .max(couple_factor * (dt * dt * 0.5 + dt * k1 * 0.5))
                .max(couple_factor * dt * k1);

            let gravity = Vec3::from_array(spec.gravity_bias);
            let gravity_acc = if gravity.is_finite() {
                gravity
            } else {
                Vec3::ZERO
            };

            // Semi-implicit Euler integration with unconditionally stable `k2_stable`.
            // Drive `response` from parent acceleration (not raw constant velocity) so steady
            // linear motion (walking, riding in a vehicle) introduces zero permanent drift.
            state.y = state.y + state.yd * dt - dx;
            let target = k2 * (gravity_acc + r * parent_accel);
            let v_rel_pre = state.yd - parent_vel;
            let couple_term = if let Some((partner_y, partner_v_rel)) = partner_coupling {
                // Taper position-coupling gain under extreme hitching `dt` so the 1-frame
                // snapshot lag stays strictly contractive (Schur determinant D < 1).
                let kappa_pos = kappa.min(0.5 * k1 / dt.max(1e-6));
                kappa_pos * (partner_y - state.y) + kappa * k1 * (partner_v_rel - v_rel_pre)
            } else {
                Vec3::ZERO
            };
            let accel = (target - state.y - k1 * v_rel_pre + couple_term) / k2_stable;
            state.yd += accel * dt;

            if !state.y.is_finite() {
                state.y = Vec3::ZERO;
            }
            if !state.yd.is_finite() {
                state.yd = parent_vel;
            }

            let max_offset_m = sanitize_non_neg(spec.max_offset_mm, default_max_offset_mm())
                * 0.001
                * effective_scale;
            let mut v_rel = state.yd - parent_vel;
            let display_y = if max_offset_m <= 0.0 {
                state.y = Vec3::ZERO;
                v_rel = Vec3::ZERO;
                Vec3::ZERO
            } else if spec.soft_clamp {
                let len = state.y.length();
                if len > 1e-9 {
                    let n = state.y / len;
                    // Safety ceiling on unconstrained internal state at `6 * max_offset_m`
                    // (`tanh(6.0) ≈ 0.9999877 < 1.0` in f32, keeping output strictly < max_offset_m).
                    let raw_cap = max_offset_m * 6.0;
                    let clamped_len = if len > raw_cap {
                        state.y = n * raw_cap;
                        let outward = v_rel.dot(n);
                        if outward > 0.0 {
                            v_rel -= n * outward;
                        }
                        raw_cap
                    } else {
                        len
                    };
                    let soft_len = max_offset_m * (clamped_len / max_offset_m).tanh();
                    let soft_damp_thresh = 0.85 * max_offset_m;
                    if soft_len > soft_damp_thresh {
                        let outward = v_rel.dot(n);
                        if outward > 0.0 {
                            let excess = ((soft_len - soft_damp_thresh) / (0.15 * max_offset_m))
                                .clamp(0.0, 1.0);
                            let damp_factor = (-excess * (two_pi_f * 2.0) * dt).exp();
                            v_rel -= n * (outward * (1.0 - damp_factor));
                        }
                    }
                    n * soft_len
                } else if len < max_offset_m {
                    state.y
                } else {
                    Vec3::ZERO
                }
            } else {
                let len_sq = state.y.length_squared();
                if len_sq > max_offset_m * max_offset_m {
                    let inv_len = 1.0 / len_sq.sqrt();
                    let n = state.y * inv_len;
                    state.y = n * max_offset_m;
                    let outward = v_rel.dot(n);
                    if outward > 0.0 {
                        v_rel -= n * outward;
                    }
                }
                state.y
            };
            let max_rel_vel = (two_pi_f * max_offset_m * 4.0).max(2.0);
            let v_rel_sq = v_rel.length_squared();
            if !v_rel.is_finite() {
                v_rel = Vec3::ZERO;
            } else if v_rel_sq > max_rel_vel * max_rel_vel {
                v_rel *= max_rel_vel / v_rel_sq.sqrt();
            }
            state.yd = parent_vel + v_rel;

            let local_offset = q_parent_world.inverse() * display_y;
            let max_rot_rad = sanitize_non_neg(spec.max_rot_deg, default_max_rot_deg())
                .to_radians()
                * effective_scale;
            let local_rot = offset_to_clamped_rotation(local_offset, max_offset_m, max_rot_rad);

            // Secondary 1-DoF volume-preserving anisotropic squash-and-stretch oscillator.
            // Hard facial unity-scale invariant: `@role:face.*` / facial bones NEVER receive
            // non-unit `local_scale` even if legacy configs specify `squash_strength > 0`.
            let squash_strength = if !is_facial_bone && spec.squash_strength.is_finite() {
                (spec.squash_strength * effective_scale).clamp(0.0, 0.6)
            } else {
                0.0
            };
            let local_scale = if squash_strength > 1e-4 {
                let sf = sanitize_pos(spec.squash_freq_hz, default_squash_freq_hz()).max(0.1);
                let sz = sanitize_pos(spec.squash_damping, default_squash_damping()).max(0.05);
                let w = TAU * sf;

                if !teleported {
                    let imp_len = incoming_impulse.length();
                    let imp_exc = if imp_len.is_finite() && imp_len > 0.0 {
                        (imp_len * 0.35 * squash_strength).min(squash_strength)
                    } else {
                        0.0
                    };
                    let accel_mag = parent_accel.length();
                    let accel_exc = if accel_mag.is_finite() && accel_mag > 4.0 {
                        (((accel_mag - 4.0) * dt) * 0.15 * squash_strength)
                            .min(squash_strength * 0.5)
                    } else {
                        0.0
                    };
                    state.squash = (state.squash + imp_exc + accel_exc)
                        .clamp(-squash_strength, squash_strength);
                }

                // Unconditionally stable implicit Euler for `s'' + 2*z*w*s' + w^2*s = 0`.
                let denom = 1.0 + 2.0 * sz * w * dt + w * w * dt * dt;
                let next_vel = (state.squash_vel - w * w * dt * state.squash) / denom;
                let next_squash = state.squash + dt * next_vel;
                if next_squash.is_finite() && next_vel.is_finite() {
                    state.squash = next_squash.clamp(-squash_strength, squash_strength);
                    state.squash_vel = next_vel;
                } else {
                    state.squash = 0.0;
                    state.squash_vel = 0.0;
                }

                let s = state.squash;
                Some([
                    (1.0 + 0.5 * s).clamp(0.55, 1.45),
                    (1.0 - s).clamp(0.55, 1.45),
                    (1.0 + 0.5 * s).clamp(0.55, 1.45),
                ])
            } else {
                state.squash = 0.0;
                state.squash_vel = 0.0;
                None
            };

            overrides.push(BonePoseOverride {
                bone_id,
                local_translation: Some(local_offset.to_array()),
                local_rotation: Some(local_rot.to_array()),
                local_scale,
                weight: 1.0,
            });
        }

        overrides
    }
}

/// Alias for [`ActorSpringBoneRuntime`] for ergonomic external references.
pub type SpringBoneRuntime = ActorSpringBoneRuntime;

/// Tuning parameters for XPBD coupled auxiliary/soft-tissue/cloth chain constraint projection.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct XpbdChainConfig {
    /// Number of Gauss-Seidel XPBD relaxation iterations per tick (`1..=16`, default `6`).
    pub iterations: u8,
    /// XPBD distance compliance `alpha` (`0.0` = inextensible rest lengths, default `0.0`).
    pub distance_compliance: f32,
    /// XPBD angular bend-limit compliance (`0.0` = strict cone clamp, default `0.0`).
    pub bend_compliance: f32,
    /// Maximum bend angle per chain joint in degrees (`1.0..=170.0`, default `35.0`).
    pub max_bend_angle_deg: f32,
    /// Default collision sphere/capsule radius per chain node in meters (default `0.015 m`).
    pub node_radius_m: f32,
    /// Extra skin/garment surface clearance margin in meters when projecting outside body volumes.
    pub collision_clearance_m: f32,
    /// When `true`, projects against all 13 body-proxy capsules in addition to torso/pelvis
    /// ellipsoids and left/right thigh capsules (default `false` — torso/pelvis/thighs only).
    pub include_all_capsules: bool,
}

impl Default for XpbdChainConfig {
    fn default() -> Self {
        Self {
            iterations: 6,
            distance_compliance: 0.0,
            bend_compliance: 0.0,
            max_bend_angle_deg: 35.0,
            node_radius_m: 0.015,
            collision_clearance_m: 0.004,
            include_all_capsules: false,
        }
    }
}

/// Diagnostic summary returned by [`solve_xpbd_chain_constraints`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct XpbdChainSolveResult {
    /// Peak relative rest-length error `|actual_len - rest_len| / rest_len` across all segments.
    pub max_length_error_ratio: f32,
    /// Peak inter-segment bend angle in degrees after projection.
    pub max_bend_angle_deg: f32,
    /// Total node/segment body-volume collision projections applied.
    pub collision_projections: usize,
}

fn push_capsule_outside_body_volume(
    probe: &OrientedCapsule,
    vol: &ActorBodyVolume,
    clearance_m: f32,
    include_all_capsules: bool,
) -> Option<Vec3> {
    let mut best_push = Vec3::ZERO;
    let mut deepest_sd = 0.0_f32;

    // Always test torso/pelvis ellipsoids (pelvis, belly, chest).
    for (_, ell) in vol.ellipsoids() {
        let c = capsule_vs_ellipsoid(probe, ell);
        if c.signed_distance_m.is_finite() && c.signed_distance_m < clearance_m {
            let pen = clearance_m - c.signed_distance_m;
            if c.signed_distance_m < deepest_sd || best_push.length_squared() <= 1e-12 {
                let n = Vec3::from_array(c.normal);
                if n.is_finite() && n.length_squared() > 1e-8 {
                    deepest_sd = c.signed_distance_m;
                    best_push = n.normalize() * pen;
                }
            }
        }
    }

    // Always test left/right thighs (and optionally all other body capsules).
    if include_all_capsules {
        for (_, cap) in vol.capsules() {
            let c = capsule_vs_capsule(probe, cap);
            if c.signed_distance_m.is_finite() && c.signed_distance_m < clearance_m {
                let pen = clearance_m - c.signed_distance_m;
                if c.signed_distance_m < deepest_sd || best_push.length_squared() <= 1e-12 {
                    let n = Vec3::from_array(c.normal);
                    if n.is_finite() && n.length_squared() > 1e-8 {
                        deepest_sd = c.signed_distance_m;
                        best_push = n.normalize() * pen;
                    }
                }
            }
        }
    } else {
        for cap in [&vol.l_thigh, &vol.r_thigh] {
            let c = capsule_vs_capsule(probe, cap);
            if c.signed_distance_m.is_finite() && c.signed_distance_m < clearance_m {
                let pen = clearance_m - c.signed_distance_m;
                if c.signed_distance_m < deepest_sd || best_push.length_squared() <= 1e-12 {
                    let n = Vec3::from_array(c.normal);
                    if n.is_finite() && n.length_squared() > 1e-8 {
                        deepest_sd = c.signed_distance_m;
                        best_push = n.normalize() * pen;
                    }
                }
            }
        }
    }

    (best_push.is_finite() && best_push.length_squared() > 1e-12).then_some(best_push)
}

/// Project an ordered world-space chain's nodes and segments strictly outside `body_volumes`
/// (torso/pelvis ellipsoids + thigh capsules, plus all limb capsules when `include_all_capsules`
/// is `true`).
///
/// When `pin_root` is `true`, node `0` stays fixed at its skeletal attachment anchor while nodes
/// `1..positions.len()` slide cleanly along the body surface. Returns total projections applied.
pub fn project_chain_outside_body_volumes(
    positions: &mut [Vec3],
    node_radii_m: &[f32],
    body_volumes: &[&ActorBodyVolume],
    clearance_m: f32,
    pin_root: bool,
    include_all_capsules: bool,
) -> usize {
    if positions.is_empty() || body_volumes.is_empty() {
        return 0;
    }
    let safe_clearance = if clearance_m.is_finite() {
        clearance_m.clamp(0.0, 0.08)
    } else {
        0.004
    };
    let start_idx = if pin_root { 1 } else { 0 };
    let default_r = node_radii_m
        .last()
        .copied()
        .filter(|r| r.is_finite() && *r >= 0.0)
        .unwrap_or(0.015)
        .clamp(0.0, 0.15);

    let radius_for = |idx: usize| -> f32 {
        node_radii_m
            .get(idx)
            .copied()
            .filter(|r| r.is_finite() && *r >= 0.0)
            .unwrap_or(default_r)
            .clamp(0.0, 0.15)
    };

    let mut total_projections = 0usize;
    // Two Gauss-Seidel passes handle concave creases (e.g. pelvis/thigh junctions) cleanly.
    for _pass in 0..2 {
        let mut moved_any = false;

        // 1. Node-sphere projection.
        for i in start_idx..positions.len() {
            if !positions[i].is_finite() {
                positions[i] = positions.get(i.saturating_sub(1)).copied().unwrap_or(Vec3::ZERO);
            }
            let r_i = radius_for(i);
            for vol in body_volumes {
                let probe = OrientedCapsule {
                    start: positions[i].to_array(),
                    end: positions[i].to_array(),
                    radius: r_i,
                };
                if let Some(push) =
                    push_capsule_outside_body_volume(&probe, vol, safe_clearance, include_all_capsules)
                {
                    positions[i] += push;
                    total_projections += 1;
                    moved_any = true;
                }
            }
        }

        // 2. Segment-capsule midspan projection (prevents long segments from chord-clipping).
        for i in 1..positions.len() {
            let p0 = positions[i - 1];
            let p1 = positions[i];
            if !p0.is_finite() || !p1.is_finite() {
                continue;
            }
            let r_seg = 0.5 * (radius_for(i - 1) + radius_for(i));
            for vol in body_volumes {
                let seg_cap = OrientedCapsule {
                    start: p0.to_array(),
                    end: p1.to_array(),
                    radius: r_seg,
                };
                if let Some(push) = push_capsule_outside_body_volume(
                    &seg_cap,
                    vol,
                    safe_clearance,
                    include_all_capsules,
                ) {
                    if i > start_idx {
                        positions[i - 1] += push * 0.4;
                        positions[i] += push * 0.6;
                    } else {
                        positions[i] += push;
                    }
                    total_projections += 1;
                    moved_any = true;
                }
            }
        }

        if !moved_any {
            break;
        }
    }

    total_projections
}

/// Iteratively solve XPBD distance (rest-length), bounded bend-angle cone, and optional
/// [`ActorBodyVolume`] collision projection constraints on an ordered world-space chain
/// (`positions[0]` = pinned root -> `positions[n - 1]` = distal tip).
///
/// Guarantees finite outputs, preserves segment rest lengths, enforces `<= cfg.max_bend_angle_deg`
/// across joints, and slides segments cleanly outside torso/pelvis/thigh body volumes.
pub fn solve_xpbd_chain_constraints(
    positions: &mut [Vec3],
    rest_lengths_m: &[f32],
    inv_masses: &[f32],
    root_forward_dir: Option<Vec3>,
    body_volumes: &[&ActorBodyVolume],
    cfg: &XpbdChainConfig,
    dt: f32,
) -> XpbdChainSolveResult {
    let n = positions.len();
    if n < 2 {
        return XpbdChainSolveResult::default();
    }

    let safe_dt = if dt.is_finite() && dt > 1e-5 {
        dt.clamp(1e-4, 0.25)
    } else {
        1.0 / 60.0
    };
    let dt2 = safe_dt * safe_dt;
    let iters = cfg.iterations.clamp(1, 16) as usize;
    let alpha_dist = if cfg.distance_compliance.is_finite() && cfg.distance_compliance > 0.0 {
        cfg.distance_compliance / dt2
    } else {
        0.0
    };
    let alpha_bend = if cfg.bend_compliance.is_finite() && cfg.bend_compliance > 0.0 {
        cfg.bend_compliance / dt2
    } else {
        0.0
    };
    let bend_relax = (1.0 / (1.0 + alpha_bend)).clamp(0.05, 1.0);
    let max_bend_rad = if cfg.max_bend_angle_deg.is_finite() {
        cfg.max_bend_angle_deg.clamp(1.0, 170.0).to_radians()
    } else {
        35.0_f32.to_radians()
    };
    let node_r = if cfg.node_radius_m.is_finite() {
        cfg.node_radius_m.clamp(0.0, 0.15)
    } else {
        0.015
    };
    let root_dir = root_forward_dir
        .filter(|v| v.is_finite() && v.length_squared() > 1e-8)
        .map(|v| v.normalize());

    // Sanitize node positions.
    if !positions[0].is_finite() {
        positions[0] = Vec3::ZERO;
    }
    let fallback_step_dir = root_dir.unwrap_or(Vec3::NEG_Z);
    let mut clean_rest = Vec::with_capacity(n - 1);
    for i in 0..(n - 1) {
        let raw_len = rest_lengths_m.get(i).copied().unwrap_or_else(|| {
            if positions[i + 1].is_finite() {
                (positions[i + 1] - positions[i]).length()
            } else {
                0.05
            }
        });
        let rest_len = if raw_len.is_finite() && raw_len > 1e-4 {
            raw_len.clamp(1e-4, 2.0)
        } else {
            0.05
        };
        clean_rest.push(rest_len);
        if !positions[i + 1].is_finite() {
            positions[i + 1] = positions[i] + fallback_step_dir * rest_len;
        }
    }

    let mut clean_inv_mass = Vec::with_capacity(n);
    clean_inv_mass.push(0.0_f32); // Root node 0 is always pinned to skeleton.
    for i in 1..n {
        let wm = inv_masses.get(i).copied().unwrap_or(1.0);
        clean_inv_mass.push(if wm.is_finite() && wm >= 0.0 { wm } else { 1.0 });
    }
    let radii = vec![node_r; n];

    let dist_relax = (1.0 / (1.0 + alpha_dist)).clamp(0.05, 1.0);

    let apply_xpbd_pair_distance = |pos: &mut [Vec3], i: usize| {
        let rest_len = clean_rest[i];
        let w0 = clean_inv_mass[i];
        let w1 = clean_inv_mass[i + 1];
        let denom = w0 + w1 + alpha_dist;
        if denom <= 1e-12 {
            return;
        }
        let delta = pos[i + 1] - pos[i];
        let len = delta.length();
        if !len.is_finite() || len <= 1e-6 {
            let ref_dir = if i > 0 {
                (pos[i] - pos[i - 1]).try_normalize().unwrap_or(fallback_step_dir)
            } else {
                fallback_step_dir
            };
            if w1 > 0.0 {
                pos[i + 1] = pos[i] + ref_dir * rest_len;
            }
            return;
        }
        let c = len - rest_len;
        let lambda = -c / denom;
        let dir = delta / len;
        pos[i] -= dir * (w0 * lambda);
        pos[i + 1] += dir * (w1 * lambda);
    };

    let apply_distance_pass = |pos: &mut [Vec3]| {
        // Symmetric forward + backward XPBD mass-weighted sweeps propagate tension both ways.
        for i in 0..(n - 1) {
            apply_xpbd_pair_distance(pos, i);
        }
        for i in (0..(n - 1)).rev() {
            apply_xpbd_pair_distance(pos, i);
        }
    };

    // Root-to-tip coupled Follow-The-Leader length + bend-cone projection so upstream segments
    // are never disturbed while preserving exact segment rest lengths and bounded joint angles.
    let apply_root_to_tip_bend_and_length = |pos: &mut [Vec3]| {
        for i in 0..(n - 1) {
            let rest_len = clean_rest[i];
            let seg = pos[i + 1] - pos[i];
            let seg_len = seg.length();
            let ref_dir = if i == 0 {
                root_dir
            } else {
                (pos[i] - pos[i - 1]).try_normalize()
            };
            let mut seg_dir = if seg_len.is_finite() && seg_len > 1e-6 {
                seg / seg_len
            } else {
                ref_dir.unwrap_or(fallback_step_dir)
            };

            if let Some(rd) = ref_dir {
                let cos_ang = rd.dot(seg_dir).clamp(-1.0, 1.0);
                let angle = cos_ang.acos();
                if angle.is_finite() && angle > max_bend_rad {
                    let excess = (angle - max_bend_rad) * bend_relax;
                    let cross = seg_dir.cross(rd);
                    let axis = if cross.length_squared() > 1e-10 {
                        cross.normalize()
                    } else {
                        let hint = if rd.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
                        rd.cross(hint).normalize_or(Vec3::X)
                    };
                    let rot = Quat::from_axis_angle(axis, excess);
                    seg_dir = (rot * seg_dir).normalize_or(rd);
                }
            }

            if clean_inv_mass[i + 1] > 0.0 {
                let target_len = if seg_len.is_finite() && seg_len > 1e-6 {
                    seg_len + (rest_len - seg_len) * dist_relax
                } else {
                    rest_len
                };
                pos[i + 1] = pos[i] + seg_dir * target_len;
            }
        }
    };

    let mut collision_projections = 0usize;

    for _ in 0..iters {
        apply_distance_pass(positions);
        apply_root_to_tip_bend_and_length(positions);
        if !body_volumes.is_empty() {
            collision_projections += project_chain_outside_body_volumes(
                positions,
                &radii,
                body_volumes,
                cfg.collision_clearance_m,
                true,
                cfg.include_all_capsules,
            );
            // Re-enforce rest length & slide cleanly along body surface after collision push-out.
            apply_root_to_tip_bend_and_length(positions);
            collision_projections += project_chain_outside_body_volumes(
                positions,
                &radii,
                body_volumes,
                cfg.collision_clearance_m,
                true,
                cfg.include_all_capsules,
            );
        }
    }

    // Compute post-solve telemetry.
    let mut max_length_error_ratio = 0.0_f32;
    let mut max_bend_angle_deg = 0.0_f32;
    for i in 0..(n - 1) {
        let len = (positions[i + 1] - positions[i]).length();
        let err = ((len - clean_rest[i]).abs() / clean_rest[i].max(1e-4)).max(0.0);
        if err.is_finite() {
            max_length_error_ratio = max_length_error_ratio.max(err);
        }
        let ref_dir = if i == 0 {
            root_dir
        } else {
            (positions[i] - positions[i - 1]).try_normalize()
        };
        if let (Some(rd), Some(sd)) = (ref_dir, (positions[i + 1] - positions[i]).try_normalize()) {
            let deg = rd.dot(sd).clamp(-1.0, 1.0).acos().to_degrees();
            if deg.is_finite() {
                max_bend_angle_deg = max_bend_angle_deg.max(deg);
            }
        }
    }

    XpbdChainSolveResult {
        max_length_error_ratio,
        max_bend_angle_deg,
        collision_projections,
    }
}

impl ActorSpringBoneRuntime {
    /// Solve XPBD coupled distance, bend-angle, and body-volume collision constraints on a
    /// world-space auxiliary/soft-tissue/cloth chain.
    #[allow(clippy::too_many_arguments)]
    pub fn solve_xpbd_chain_constraints(
        &self,
        positions: &mut [Vec3],
        rest_lengths_m: &[f32],
        inv_masses: &[f32],
        root_forward_dir: Option<Vec3>,
        body_volumes: &[&ActorBodyVolume],
        cfg: &XpbdChainConfig,
        dt: f32,
    ) -> XpbdChainSolveResult {
        solve_xpbd_chain_constraints(
            positions,
            rest_lengths_m,
            inv_masses,
            root_forward_dir,
            body_volumes,
            cfg,
            dt,
        )
    }

    /// Project a coupled auxiliary/soft-tissue/cloth chain strictly outside `body_volumes`
    /// torso/pelvis/thigh ellipsoids and capsules.
    pub fn project_chain_outside_body_volumes(
        &self,
        positions: &mut [Vec3],
        node_radii_m: &[f32],
        body_volumes: &[&ActorBodyVolume],
        clearance_m: f32,
        pin_root: bool,
        include_all_capsules: bool,
    ) -> usize {
        project_chain_outside_body_volumes(
            positions,
            node_radii_m,
            body_volumes,
            clearance_m,
            pin_root,
            include_all_capsules,
        )
    }

    /// Step an ordered coupled auxiliary/soft-tissue/cloth bone chain through second-order spring
    /// dynamics followed by XPBD rest-length, bend-limit, and [`ActorBodyVolume`] collision
    /// projection, emitting local rotation [`BonePoseOverride`]s with strictly `local_scale: None`.
    #[allow(clippy::too_many_arguments)]
    pub fn step_xpbd_chain(
        &mut self,
        specs: &[SpringBoneSpec],
        world_poses: &[(u16, TransformPod)],
        collision_impulses: &[(u16, Vec3)],
        body_volumes: &[&ActorBodyVolume],
        cfg: &XpbdChainConfig,
        dt: f32,
    ) -> (Vec<BonePoseOverride>, XpbdChainSolveResult) {
        if specs.len() < 2 || !self.scale.is_finite() || self.scale <= 1e-4 || !dt.is_finite() || dt <= 0.0 {
            return (Vec::new(), XpbdChainSolveResult::default());
        }

        // First advance base second-order spring dynamics so gravity/inertia/impulses update state.
        let base_overrides = self.step(specs, world_poses, collision_impulses, dt);
        if base_overrides.len() < 2 {
            return (base_overrides, XpbdChainSolveResult::default());
        }

        let mut pose_map: BTreeMap<u16, TransformPod> = BTreeMap::new();
        for &(id, tf) in world_poses {
            pose_map.insert(id, tf);
        }

        let n = specs.len();
        let mut bone_ids = Vec::with_capacity(n);
        let mut rest_world_pos = Vec::with_capacity(n);
        let mut world_rot = Vec::with_capacity(n);
        let mut sim_positions = Vec::with_capacity(n);

        for (i, spec) in specs.iter().enumerate() {
            let bid = resolve_bone_id(&spec.bone);
            bone_ids.push(bid);
            let tf = pose_map.get(&bid).copied().unwrap_or(TransformPod::IDENTITY);
            let p_rest = tf.position_vec3();
            let p_clean = if p_rest.is_finite() { p_rest } else { Vec3::ZERO };
            let r_clean = tf.rotation_quat();
            rest_world_pos.push(p_clean);
            world_rot.push(r_clean);
            let spring_y = if i == 0 {
                Vec3::ZERO
            } else {
                self.states
                    .get(&bid)
                    .map_or(Vec3::ZERO, |st| if st.y.is_finite() { st.y } else { Vec3::ZERO })
            };
            sim_positions.push(p_clean + spring_y);
        }

        let mut rest_lengths = Vec::with_capacity(n - 1);
        for i in 0..(n - 1) {
            let len = (rest_world_pos[i + 1] - rest_world_pos[i]).length();
            rest_lengths.push(if len.is_finite() && len > 1e-4 { len } else { 0.05 });
        }
        let inv_masses = vec![1.0_f32; n];
        let root_fwd = (rest_world_pos[1] - rest_world_pos[0]).try_normalize();

        let solve_res = solve_xpbd_chain_constraints(
            &mut sim_positions,
            &rest_lengths,
            &inv_masses,
            root_fwd,
            body_volumes,
            cfg,
            dt,
        );

        // Sync constrained world displacements back into channel states for temporal coherence
        // and convert segment direction deltas into clean local BonePoseOverrides (local_scale: None).
        let mut overrides = Vec::with_capacity(n - 1);
        for i in 0..(n - 1) {
            if let Some(st) = self.states.get_mut(&bone_ids[i + 1]) {
                let constrained_y = sim_positions[i + 1] - rest_world_pos[i + 1];
                if constrained_y.is_finite() {
                    st.y = constrained_y;
                }
            }
            let rest_dir = (rest_world_pos[i + 1] - rest_world_pos[i])
                .try_normalize()
                .unwrap_or(Vec3::NEG_Z);
            let solved_dir = (sim_positions[i + 1] - sim_positions[i])
                .try_normalize()
                .unwrap_or(rest_dir);
            let delta_world = Quat::from_rotation_arc(rest_dir, solved_dir);
            let q_parent = world_rot[i];
            let local_rot_raw = (q_parent.inverse() * delta_world * q_parent).normalize();
            let local_rot = if local_rot_raw.is_finite() {
                local_rot_raw
            } else {
                Quat::IDENTITY
            };
            overrides.push(BonePoseOverride {
                bone_id: bone_ids[i],
                local_translation: None,
                local_rotation: Some(local_rot.to_array()),
                local_scale: None,
                weight: 1.0,
            });
        }

        (overrides, solve_res)
    }
}

/// Phase-continuous integrator for procedural breathing when exertion meters change over time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BreathingPhaseState {
    /// Integrated breathing phase in radians, wrapped smoothly modulo `4π` so both
    /// primary chest cycles (`phase`, `2 * phase`) and half-frequency sway (`0.5 * phase`)
    /// stay $C^1$-continuous forever.
    pub phase_rad: f32,
}

impl BreathingPhaseState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.phase_rad = 0.0;
    }

    /// Advance the breathing phase by `dt` seconds at the instantaneous frequency derived
    /// from `(stamina, stress, engagement)` and return the resulting phase in radians.
    pub fn advance(&mut self, dt: f32, stamina: f32, stress: f32, engagement: f32) -> f32 {
        let safe_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let freq_hz = breathing_freq_hz(stamina, stress, engagement);
        if !self.phase_rad.is_finite() {
            self.phase_rad = 0.0;
        }
        self.phase_rad = (self.phase_rad + TAU * freq_hz * safe_dt).rem_euclid(2.0 * TAU);
        self.phase_rad
    }

    /// Advance the integrated phase by `dt` seconds and evaluate breathing overrides.
    pub fn step(
        &mut self,
        dt: f32,
        stamina: f32,
        stress: f32,
        engagement: f32,
    ) -> Vec<BonePoseOverride> {
        let phase = self.advance(dt, stamina, stress, engagement);
        compute_procedural_breathing_at_phase(phase, stamina, stress, engagement)
    }
}

fn breathing_exertion(stamina: f32, stress: f32, engagement: f32) -> (f32, f32) {
    let stamina_n = clamp_unit(stamina);
    let stress_n = clamp_unit(stress);
    let engagement_n = clamp_unit(engagement);
    let fatigue = 1.0 - stamina_n;
    let exertion = (0.55 * fatigue + 0.30 * stress_n + 0.15 * engagement_n).clamp(0.0, 1.0);
    (exertion, engagement_n)
}

fn breathing_freq_hz(stamina: f32, stress: f32, engagement: f32) -> f32 {
    let (exertion, _) = breathing_exertion(stamina, stress, engagement);
    // 0.25 Hz at calm rest up to 0.65 Hz under full exertion/stress.
    0.25 + 0.40 * exertion
}

/// Evaluate procedural chest expansion and micro-sway on `SKEL_Spine2` and `SKEL_Spine3`
/// at an explicit continuous `phase_rad`.
pub fn compute_procedural_breathing_at_phase(
    phase_rad: f32,
    stamina: f32,
    stress: f32,
    engagement: f32,
) -> Vec<BonePoseOverride> {
    let phase = if phase_rad.is_finite() { phase_rad } else { 0.0 };
    let (exertion, engagement_n) = breathing_exertion(stamina, stress, engagement);

    let amp_scale = 0.35 + 0.65 * exertion;
    let chest_cycle = 0.5 * (phase.sin() + 0.25 * (2.0 * phase).sin());

    // Engagement damps lateral micro-sway for steadier focus.
    let sway_damping = 1.0 - 0.35 * engagement_n;
    let sway = (0.5 * phase + 0.7).sin() * sway_damping;

    // z_up_rh: -Y is forward, +Z is up, +X is left.
    let spine2_trans = Vec3::new(
        0.0,
        -0.0025 * amp_scale * chest_cycle,
        0.0030 * amp_scale * chest_cycle,
    );
    let spine2_rot = Quat::from_euler(
        EulerRot::XYZ,
        0.018 * amp_scale * chest_cycle,
        0.006 * amp_scale * sway,
        0.008 * amp_scale * sway,
    )
    .normalize();

    let spine3_trans = Vec3::new(
        0.0,
        -0.0035 * amp_scale * chest_cycle,
        0.0040 * amp_scale * chest_cycle,
    );
    let spine3_rot = Quat::from_euler(
        EulerRot::XYZ,
        0.025 * amp_scale * chest_cycle,
        -0.005 * amp_scale * sway,
        0.010 * amp_scale * sway,
    )
    .normalize();

    vec![
        BonePoseOverride {
            bone_id: SKEL_SPINE2,
            local_translation: Some(spine2_trans.to_array()),
            local_rotation: Some(spine2_rot.to_array()),
            local_scale: None,
            weight: 1.0,
        },
        BonePoseOverride {
            bone_id: SKEL_SPINE3,
            local_translation: Some(spine3_trans.to_array()),
            local_rotation: Some(spine3_rot.to_array()),
            local_scale: None,
            weight: 1.0,
        },
    ]
}

/// Compute auto-damped procedural chest expansion and micro-sway on `SKEL_Spine2`
/// and `SKEL_Spine3` scaled continuously by normalized `stamina`, `stress`, and `engagement`.
///
/// For time-varying exertion meters, prefer [`BreathingPhaseState::step`] for phase continuity.
pub fn compute_procedural_breathing(
    time_sec: f32,
    stamina: f32,
    stress: f32,
    engagement: f32,
) -> Vec<BonePoseOverride> {
    let t = if time_sec.is_finite() { time_sec } else { 0.0 };
    let freq_hz = breathing_freq_hz(stamina, stress, engagement);
    let phase = TAU * freq_hz * t;
    compute_procedural_breathing_at_phase(phase, stamina, stress, engagement)
}

fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sanitize_pos(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

fn sanitize_non_neg(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value >= 0.0 {
        value
    } else {
        fallback
    }
}

/// Compute effective damping ratio, optionally blending with speed-adaptive slow-drift damping.
fn effective_damping_ratio(base_damping: f32, adaptive_damping: bool, rel_speed_mps: f32) -> f32 {
    let base = sanitize_pos(base_damping, default_damping()).max(0.05);
    if !adaptive_damping {
        return base;
    }
    let adaptive = crate::subtle_contact::adaptive_damping_ratio(rel_speed_mps);
    (0.5 * base + 0.5 * adaptive).max(0.05)
}

/// Resolve a `coupled_with` reference (channel `id`, concrete bone name, or `@role:*` token)
/// into `(partner_bone_id, partner_bone_name)`.
fn resolve_partner_bone<'a>(specs: &'a [SpringBoneSpec], partner: &'a str) -> (u16, &'a str) {
    if let Some(found) = specs.iter().find(|s| s.id == partner) {
        (resolve_bone_id(&found.bone), found.bone.as_str())
    } else {
        (resolve_bone_id(partner), partner)
    }
}

fn lateral_side(name: &str) -> Option<i8> {
    let mut has_left = false;
    let mut has_right = false;
    for tok in name.split(['_', '.', '-', ':', '/']) {
        if tok.eq_ignore_ascii_case("l") || tok.eq_ignore_ascii_case("left") {
            has_left = true;
        } else if tok.eq_ignore_ascii_case("r") || tok.eq_ignore_ascii_case("right") {
            has_right = true;
        }
    }
    match (has_left, has_right) {
        (true, false) => Some(1),
        (false, true) => Some(-1),
        _ => None,
    }
}

fn is_bilateral_pair(a: &str, b: &str) -> bool {
    match (lateral_side(a), lateral_side(b)) {
        (Some(sa), Some(sb)) => sa == -sb,
        _ => false,
    }
}

/// Smooth, singularity-free mapping from parent-local displacement `(dx, dy, dz)` in `z_up_rh`
/// (`-Y` forward, `+Z` up, `+X` left) to a clamped anatomical rotation quaternion.
///
/// Maps lateral sway (`+X`) to roll around `+Y`, anterior-posterior sway (`±Y`) and vertical
/// bounce/sag (`±Z`) continuously to pitch around `+X`, eliminating any 90° axis snap or 2×
/// angle jump when passing through pure `±Z`.
fn offset_to_clamped_rotation(local_offset: Vec3, max_offset_m: f32, max_rot_rad: f32) -> Quat {
    if max_rot_rad <= 1e-6 || max_offset_m <= 1e-6 || !local_offset.is_finite() {
        return Quat::IDENTITY;
    }
    let u = local_offset / max_offset_m;
    let rot_vec = Vec3::new((-u.y - 0.5 * u.z) * max_rot_rad, u.x * max_rot_rad, 0.0);
    let mag_sq = rot_vec.length_squared();
    if !mag_sq.is_finite() || mag_sq <= 1e-12 {
        return Quat::IDENTITY;
    }
    let mag = mag_sq.sqrt();
    let clamped_angle = mag.min(max_rot_rad);
    let axis = rot_vec / mag;
    Quat::from_axis_angle(axis, clamped_angle).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_spec() -> SpringBoneSpec {
        SpringBoneSpec {
            id: "chest_jiggle".to_string(),
            bone: "SKEL_Spine3".to_string(),
            freq_hz: 4.0,
            damping: 0.55,
            response: 0.2,
            max_offset_mm: 25.0,
            max_rot_deg: 18.0,
            gravity_bias: [0.0, 0.0, -1.5],
            ..SpringBoneSpec::default()
        }
    }

    #[test]
    fn unconditional_stability_across_framerates() {
        let spec = test_spec();
        let bone_id = resolve_bone_id(&spec.bone);

        for &hz in &[30.0_f32, 60.0, 120.0, 240.0] {
            let dt = 1.0 / hz;
            let mut runtime = ActorSpringBoneRuntime::default();
            let steps = (hz * 2.0) as usize;

            for i in 0..steps {
                let t = i as f32 * dt;
                let pos = [0.15 * (t * 8.0).sin(), -0.25 * t, 1.2 + 0.05 * (t * 12.0).cos()];
                let pose = TransformPod::from_glam(Vec3::from_array(pos), Quat::IDENTITY);
                let overrides = runtime.step(
                    std::slice::from_ref(&spec),
                    &[(bone_id, pose)],
                    &[],
                    dt,
                );

                assert_eq!(overrides.len(), 1, "expected 1 override at {hz} Hz");
                let ov = &overrides[0];
                assert_eq!(ov.bone_id, bone_id);
                assert!((ov.weight - 1.0).abs() < 1e-6);

                let trans = Vec3::from_array(ov.local_translation.unwrap());
                assert!(trans.is_finite(), "non-finite translation at {hz} Hz");
                assert!(
                    trans.length() <= 0.025 + 1e-4,
                    "translation exceeded clamp at {hz} Hz: {}",
                    trans.length()
                );

                let rot = Quat::from_array(ov.local_rotation.unwrap());
                assert!(rot.is_finite(), "non-finite rotation at {hz} Hz");
                assert!((rot.length() - 1.0).abs() < 1e-4);
            }

            let state = runtime.channel_state(bone_id).unwrap();
            assert!(state.y.is_finite());
            assert!(state.yd.is_finite());
        }
    }

    #[test]
    fn collision_impulse_recoils_and_settles_toward_rest() {
        let spec = SpringBoneSpec {
            id: "ponytail".to_string(),
            bone: "SKEL_Head".to_string(),
            freq_hz: 4.0,
            damping: 0.65,
            response: 0.0,
            max_offset_mm: 30.0,
            max_rot_deg: 20.0,
            gravity_bias: [0.0, 0.0, 0.0],
            ..SpringBoneSpec::default()
        };
        let bone_id = resolve_bone_id(&spec.bone);
        let pose = TransformPod::IDENTITY;
        let mut runtime = ActorSpringBoneRuntime::default();
        let dt = 1.0 / 60.0;

        // Apply strong collision impulse on frame 0.
        let overrides_hit = runtime.step(
            std::slice::from_ref(&spec),
            &[(bone_id, pose)],
            &[(bone_id, Vec3::new(0.8, 0.0, 0.0))],
            dt,
        );
        let recoil_x = overrides_hit[0].local_translation.unwrap()[0];
        assert!(recoil_x > 0.005, "expected positive X recoil, got {recoil_x}");

        let mut peak = recoil_x;
        for _ in 0..10 {
            let ov = runtime.step(std::slice::from_ref(&spec), &[(bone_id, pose)], &[], dt);
            peak = peak.max(Vec3::from_array(ov[0].local_translation.unwrap()).length());
        }

        // Settle over 2 seconds with no further impulses.
        let mut final_len = peak;
        for _ in 0..120 {
            let ov = runtime.step(std::slice::from_ref(&spec), &[(bone_id, pose)], &[], dt);
            final_len = Vec3::from_array(ov[0].local_translation.unwrap()).length();
        }
        assert!(
            final_len < peak * 0.05 && final_len < 1e-3,
            "expected damped settle toward rest; peak={peak}, final={final_len}"
        );
    }

    #[test]
    fn zero_scale_produces_empty_overrides() {
        let spec = test_spec();
        let bone_id = resolve_bone_id(&spec.bone);
        let mut runtime = ActorSpringBoneRuntime {
            scale: 0.0,
            ..Default::default()
        };

        let overrides = runtime.step(
            &[spec],
            &[(bone_id, TransformPod::IDENTITY)],
            &[(bone_id, Vec3::new(1.0, 0.0, 0.0))],
            1.0 / 60.0,
        );
        assert!(overrides.is_empty());
    }

    #[test]
    fn procedural_breathing_is_bounded_and_smooth() {
        let meters = [
            (1.0_f32, 0.0_f32, 0.0_f32),
            (0.5, 0.5, 0.5),
            (0.0, 1.0, 1.0),
            (f32::NAN, -2.0, 5.0),
        ];

        for &(stamina, stress, engagement) in &meters {
            let mut prev_s2: Option<Vec3> = None;
            for step in 0..240 {
                let t = step as f32 / 60.0;
                let overrides = compute_procedural_breathing(t, stamina, stress, engagement);
                assert_eq!(overrides.len(), 2);
                assert_eq!(overrides[0].bone_id, SKEL_SPINE2);
                assert_eq!(overrides[1].bone_id, SKEL_SPINE3);

                for ov in &overrides {
                    let tr = Vec3::from_array(ov.local_translation.unwrap());
                    let rot = Quat::from_array(ov.local_rotation.unwrap());
                    assert!(tr.is_finite());
                    assert!(rot.is_finite());
                    assert!(tr.length() <= 0.01, "breathing translation too large: {tr:?}");
                    assert!((rot.length() - 1.0).abs() < 1e-4);
                }

                let cur_s2 = Vec3::from_array(overrides[0].local_translation.unwrap());
                if let Some(prev) = prev_s2 {
                    let delta = (cur_s2 - prev).length();
                    assert!(delta < 0.002, "breathing step discontinuity: {delta}");
                }
                prev_s2 = Some(cur_s2);
            }
        }
    }

    #[test]
    fn spec_serde_defaults_and_deny_unknown_fields() {
        let json = r#"{"id":"cape","bone":"SKEL_Spine2"}"#;
        let spec: SpringBoneSpec = serde_json::from_str(json).expect("valid minimal spec");
        assert!((spec.freq_hz - 4.0).abs() < 1e-6);
        assert!((spec.damping - 0.55).abs() < 1e-6);
        assert!((spec.response - 0.0).abs() < 1e-6);
        assert!((spec.max_offset_mm - 25.0).abs() < 1e-6);
        assert!((spec.max_rot_deg - 18.0).abs() < 1e-6);
        assert_eq!(spec.gravity_bias, [0.0, 0.0, 0.0]);
        assert!(!spec.soft_clamp);
        assert!((spec.squash_strength - 0.0).abs() < 1e-6);
        assert!((spec.squash_freq_hz - 5.0).abs() < 1e-6);
        assert!((spec.squash_damping - 0.30).abs() < 1e-6);
        assert!(spec.coupled_with.is_none());
        assert!((spec.coupling_strength - 0.0).abs() < 1e-6);
        assert!(!spec.adaptive_damping);

        let bad_json = r#"{"id":"cape","bone":"SKEL_Spine2","extra":1}"#;
        assert!(serde_json::from_str::<SpringBoneSpec>(bad_json).is_err());
    }

    #[test]
    fn variable_hitching_dt_and_nan_inf_are_stable() {
        let mut rt = ActorSpringBoneRuntime::new();
        let specs = [SpringBoneSpec {
            id: "antenna".to_string(),
            bone: "800".to_string(),
            freq_hz: 5.0,
            damping: 0.5,
            response: 0.4,
            max_offset_mm: 40.0,
            max_rot_deg: 20.0,
            gravity_bias: [0.0, 0.0, -1.0],
            ..SpringBoneSpec::default()
        }];
        let bone_id = resolve_bone_id("800");
        let poses = [(
            bone_id,
            TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.0), Quat::IDENTITY),
        )];
        let dts = [0.001, 0.25, 0.008, 0.12, 0.016, 0.30, 0.004];
        for (i, &dt) in dts.iter().enumerate() {
            let impulses = if i == 1 {
                vec![(bone_id, Vec3::new(1.5, -0.5, 0.2))]
            } else {
                Vec::new()
            };
            let out = rt.step(&specs, &poses, &impulses, dt);
            assert_eq!(out.len(), 1);
            let tr = Vec3::from_array(out[0].local_translation.unwrap());
            let rot = Quat::from_array(out[0].local_rotation.unwrap());
            assert!(tr.is_finite());
            assert!(rot.is_finite());
            assert!(tr.length() <= 0.04 + 1e-5);
        }

        // NaN/Inf inputs must return empty or finite outputs without poisoning state.
        assert!(rt.step(&specs, &poses, &[], f32::NAN).is_empty());
        assert!(rt.step(&specs, &poses, &[], f32::INFINITY).is_empty());
        assert!(rt.step(&specs, &poses, &[], 0.0).is_empty());

        let nan_poses = [(
            bone_id,
            TransformPod {
                position: [f32::NAN, f32::INFINITY, 0.0],
                rotation: [f32::NAN, 0.0, 0.0, 1.0],
            },
        )];
        let nan_impulses = [(bone_id, Vec3::splat(f32::NAN))];
        let safe = rt.step(&specs, &nan_poses, &nan_impulses, 0.016);
        assert_eq!(safe.len(), 1);
        assert!(Vec3::from_array(safe[0].local_translation.unwrap()).is_finite());
        assert!(Quat::from_array(safe[0].local_rotation.unwrap()).is_finite());
    }

    #[test]
    fn three_bone_articulated_prop_spring_chain() {
        let mut rt = ActorSpringBoneRuntime::new();
        let specs = [
            SpringBoneSpec {
                id: "prop_seg_0".to_string(),
                bone: "900".to_string(),
                freq_hz: 4.5,
                damping: 0.6,
                max_offset_mm: 30.0,
                max_rot_deg: 15.0,
                ..SpringBoneSpec::default()
            },
            SpringBoneSpec {
                id: "prop_seg_1".to_string(),
                bone: "901".to_string(),
                freq_hz: 3.5,
                damping: 0.55,
                max_offset_mm: 35.0,
                max_rot_deg: 18.0,
                ..SpringBoneSpec::default()
            },
            SpringBoneSpec {
                id: "prop_seg_2".to_string(),
                bone: "902".to_string(),
                freq_hz: 2.8,
                damping: 0.5,
                max_offset_mm: 40.0,
                max_rot_deg: 22.0,
                ..SpringBoneSpec::default()
            },
        ];

        let b0 = resolve_bone_id("900");
        let b1 = resolve_bone_id("901");
        let b2 = resolve_bone_id("902");
        let poses = [
            (b0, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.5), Quat::IDENTITY)),
            (b1, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.8), Quat::IDENTITY)),
            (b2, TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.1), Quat::IDENTITY)),
        ];

        let out_hit = rt.step(
            &specs,
            &poses,
            &[(b1, Vec3::new(0.4, 0.0, 0.0)), (b2, Vec3::new(0.8, 0.0, 0.0))],
            1.0 / 60.0,
        );
        assert_eq!(out_hit.len(), 3);
        let disp_b2 = Vec3::from_array(out_hit[2].local_translation.unwrap()).length();
        assert!(disp_b2 > 1e-4, "expected tip displacement from impulse");

        for _ in 0..180 {
            rt.step(&specs, &poses, &[], 1.0 / 60.0);
        }
        let settled_b2 = rt.channel_state(b2).unwrap().y.length();
        assert!(settled_b2 < 1e-3, "expected 3-bone prop to settle, got {settled_b2}");
    }

    #[test]
    fn constant_velocity_produces_zero_permanent_drift_with_nonzero_response() {
        let spec = SpringBoneSpec {
            id: "chest_response".to_string(),
            bone: "SKEL_Spine3".to_string(),
            freq_hz: 4.0,
            damping: 0.6,
            response: 1.2,
            max_offset_mm: 30.0,
            max_rot_deg: 20.0,
            gravity_bias: [0.0, 0.0, 0.0],
            ..SpringBoneSpec::default()
        };
        let bone_id = resolve_bone_id(&spec.bone);
        let mut rt = ActorSpringBoneRuntime::new();
        let dt = 1.0 / 60.0;
        let vel = Vec3::new(0.0, -8.0, 0.0); // 8 m/s steady sprint / vehicle motion

        for step in 0..240 {
            let pos = vel * (step as f32 * dt);
            let pose = TransformPod::from_glam(pos, Quat::IDENTITY);
            rt.step(std::slice::from_ref(&spec), &[(bone_id, pose)], &[], dt);
        }

        let state = rt.channel_state(bone_id).unwrap();
        assert!(
            state.y.length() < 1e-3,
            "constant velocity with response!=0 must settle to 0 drift, got {:?}",
            state.y
        );
    }

    #[test]
    fn offset_to_clamped_rotation_is_continuous_across_pure_z_bounce() {
        let max_off = 0.025;
        let max_rot = 20.0_f32.to_radians();
        let mut prev: Option<Quat> = None;
        // Sweep across pure +Z axis from x = +0.005 through 0.0 to -0.005 at z = +0.025.
        for i in -20..=20 {
            let x = i as f32 * 0.00025;
            let q = offset_to_clamped_rotation(Vec3::new(x, 0.0, max_off), max_off, max_rot);
            assert!(q.is_finite());
            if let Some(p) = prev {
                let step_deg = p.angle_between(q).to_degrees();
                assert!(
                    step_deg < 0.5,
                    "discontinuity near +Z axis at x={x}: jumped {step_deg:.3} deg"
                );
            }
            prev = Some(q);
        }

        // Sweep vertically through origin from -Z to +Z.
        let mut prev_z: Option<Quat> = None;
        for i in -20..=20 {
            let z = (i as f32 / 20.0) * max_off;
            let q = offset_to_clamped_rotation(Vec3::new(0.0, 0.0, z), max_off, max_rot);
            if let Some(p) = prev_z {
                let step_deg = p.angle_between(q).to_degrees();
                assert!(
                    step_deg < 1.0,
                    "discontinuity along pure Z bounce at z={z}: jumped {step_deg:.3} deg"
                );
            }
            prev_z = Some(q);
        }
    }

    #[test]
    fn teleport_spike_resets_spring_and_uses_parent_bone_rotation() {
        let spec = SpringBoneSpec {
            id: "chest_parent_rot".to_string(),
            bone: "SKEL_Spine3".to_string(),
            freq_hz: 4.0,
            damping: 0.6,
            response: 0.0,
            max_offset_mm: 30.0,
            max_rot_deg: 20.0,
            gravity_bias: [0.0, 0.0, 0.0],
            ..SpringBoneSpec::default()
        };
        let dt = 1.0 / 60.0;
        let mut rt = ActorSpringBoneRuntime::new();
        // Parent SKEL_Spine2 rotated +90 deg around Z; child SKEL_Spine3 has identity rotation.
        let parent_rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let poses_0 = [
            (SKEL_SPINE2, TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.2), parent_rot)),
            (SKEL_SPINE3, TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.4), Quat::IDENTITY)),
        ];
        // World +X impulse should map into parent local -Y (since parent +X -> world +Y, parent -Y -> world +X).
        let out = rt.step(
            std::slice::from_ref(&spec),
            &poses_0,
            &[(SKEL_SPINE3, Vec3::new(0.6, 0.0, 0.0))],
            dt,
        );
        let local_t = Vec3::from_array(out[0].local_translation.unwrap());
        assert!(
            local_t.y < -0.005 && local_t.x.abs() < 1e-4,
            "expected world +X offset rotated by parent_rot^-1 into local -Y, got {local_t:?}"
        );

        // Teleport actor 5 meters away (> 0.5m threshold) -> spring must reset cleanly to 0.
        let poses_tp = [
            (SKEL_SPINE2, TransformPod::from_glam(Vec3::new(5.0, 0.0, 1.2), parent_rot)),
            (SKEL_SPINE3, TransformPod::from_glam(Vec3::new(5.0, 0.0, 1.4), Quat::IDENTITY)),
        ];
        let out_tp = rt.step(std::slice::from_ref(&spec), &poses_tp, &[], dt);
        let tp_t = Vec3::from_array(out_tp[0].local_translation.unwrap());
        assert!(
            tp_t.length() < 1e-5,
            "teleport > 0.5m must reset spring cleanly, got {tp_t:?}"
        );
        let st = rt.channel_state(SKEL_SPINE3).unwrap();
        assert!(st.yd.length() < 1e-5);
    }

    #[test]
    fn phase_continuous_breathing_has_no_snap_when_exertion_changes_late_in_session() {
        let mut state = BreathingPhaseState::new();
        let dt = 1.0 / 60.0;
        // Run calm for 120 seconds (7200 ticks).
        let mut prev_pos = Vec3::ZERO;
        for _ in 0..7200 {
            let ov = state.step(dt, 1.0, 0.0, 0.0);
            prev_pos = Vec3::from_array(ov[0].local_translation.unwrap());
        }
        // Ramp exertion smoothly over 1 second (even a sudden step in frequency must not
        // cause a discontinuous phase jump like `2*pi*df*120s`!).
        let ov_jump = state.step(dt, 0.0, 1.0, 0.5);
        let cur_pos = Vec3::from_array(ov_jump[0].local_translation.unwrap());
        // Amplitude changes from 0.35 -> 1.0 (at most ~0.0025m), never an arbitrary phase flip.
        let delta = (cur_pos - prev_pos).length();
        assert!(
            delta < 0.004,
            "phase-continuous breathing must not phase-snap at t=120s, got delta={delta:.6}"
        );
        // Check smoothness across the 4π phase wrap boundary.
        state.phase_rad = 2.0 * TAU - 0.01;
        let before_wrap = state.step(0.0, 0.5, 0.5, 0.5);
        let after_wrap = state.step(dt, 0.5, 0.5, 0.5);
        let wrap_delta = (Vec3::from_array(after_wrap[0].local_translation.unwrap())
            - Vec3::from_array(before_wrap[0].local_translation.unwrap()))
        .length();
        assert!(
            wrap_delta < 0.001,
            "4pi wrap must be seamless for both chest cycle and 0.5*phase sway, got {wrap_delta}"
        );
    }

    #[test]
    fn soft_clamp_smoothly_compresses_stacked_impulses_below_limit() {
        let max_m = 0.025_f32;
        let soft_spec = SpringBoneSpec {
            id: "soft_pad".to_string(),
            bone: "850".to_string(),
            freq_hz: 4.0,
            damping: 0.55,
            max_offset_mm: 25.0,
            max_rot_deg: 20.0,
            soft_clamp: true,
            ..SpringBoneSpec::default()
        };
        let hard_spec = SpringBoneSpec {
            soft_clamp: false,
            ..soft_spec.clone()
        };
        let bone_id = resolve_bone_id("850");
        let poses = [(bone_id, TransformPod::IDENTITY)];
        let dt = 1.0 / 60.0;

        // Escalating single impulses must stay strictly below max_offset_m and increase monotonically.
        let mut prev_disp = 0.0_f32;
        let mut soft_at_3 = 0.0_f32;
        let mut soft_at_6 = 0.0_f32;
        for &imp in &[0.5_f32, 1.5, 3.0, 6.0, 20.0] {
            let mut rt = ActorSpringBoneRuntime::new();
            let out = rt.step(
                std::slice::from_ref(&soft_spec),
                &poses,
                &[(bone_id, Vec3::new(0.0, imp, 0.0))],
                dt,
            );
            let disp = Vec3::from_array(out[0].local_translation.unwrap()).length();
            assert!(disp.is_finite(), "non-finite displacement for impulse {imp}");
            assert!(
                disp < max_m,
                "soft_clamp must stay strictly < max_offset_m ({max_m}), got {disp} for imp={imp}"
            );
            assert!(
                disp > prev_disp,
                "soft_clamp must increase monotonically: imp={imp} gave {disp} <= prev {prev_disp}"
            );
            if (imp - 3.0).abs() < 1e-4 {
                soft_at_3 = disp;
            }
            if (imp - 6.0).abs() < 1e-4 {
                soft_at_6 = disp;
            }
            prev_disp = disp;
        }

        // Hard clamp flat-tops identically at max_offset_m on large impulses, unlike soft_clamp.
        let mut rt_h3 = ActorSpringBoneRuntime::new();
        let h3 = Vec3::from_array(
            rt_h3.step(
                std::slice::from_ref(&hard_spec),
                &poses,
                &[(bone_id, Vec3::new(0.0, 3.0, 0.0))],
                dt,
            )[0]
            .local_translation
            .unwrap(),
        )
        .length();
        let mut rt_h6 = ActorSpringBoneRuntime::new();
        let h6 = Vec3::from_array(
            rt_h6.step(
                std::slice::from_ref(&hard_spec),
                &poses,
                &[(bone_id, Vec3::new(0.0, 6.0, 0.0))],
                dt,
            )[0]
            .local_translation
            .unwrap(),
        )
        .length();
        assert!((h3 - max_m).abs() < 1e-5 && (h6 - max_m).abs() < 1e-5);
        assert!(soft_at_6 > soft_at_3 && soft_at_6 < max_m);

        // Stacked impulses on consecutive frames push further smoothly without flat-topping or NaN.
        let mut rt_single = ActorSpringBoneRuntime::new();
        let mut rt_stacked = ActorSpringBoneRuntime::new();
        rt_single.step(
            std::slice::from_ref(&soft_spec),
            &poses,
            &[(bone_id, Vec3::new(0.0, 1.5, 0.0))],
            dt,
        );
        rt_stacked.step(
            std::slice::from_ref(&soft_spec),
            &poses,
            &[(bone_id, Vec3::new(0.0, 1.5, 0.0))],
            dt,
        );
        let d_single = Vec3::from_array(
            rt_single.step(std::slice::from_ref(&soft_spec), &poses, &[], dt)[0]
                .local_translation
                .unwrap(),
        )
        .length();
        let d_stacked = Vec3::from_array(
            rt_stacked.step(
                std::slice::from_ref(&soft_spec),
                &poses,
                &[(bone_id, Vec3::new(0.0, 2.0, 0.0))],
                dt,
            )[0]
            .local_translation
            .unwrap(),
        )
        .length();
        assert!(
            d_stacked > d_single && d_stacked < max_m,
            "stacked impact should push strictly further below max_m: single={d_single}, stacked={d_stacked}"
        );

        // Settle cleanly back to rest.
        let mut settled = d_stacked;
        for _ in 0..180 {
            let out = rt_stacked.step(std::slice::from_ref(&soft_spec), &poses, &[], dt);
            let tr = Vec3::from_array(out[0].local_translation.unwrap());
            assert!(tr.is_finite() && tr.length() < max_m);
            settled = tr.length();
        }
        assert!(settled < 1e-3, "soft_clamp channel should settle cleanly, got {settled}");
    }

    #[test]
    fn squash_oscillator_preserves_volume_rebounds_and_respects_zero_strength() {
        let bone_id = resolve_bone_id("860");
        let poses = [(bone_id, TransformPod::IDENTITY)];
        let dt = 1.0 / 60.0;

        // When squash_strength == 0.0, local_scale MUST remain None.
        let zero_spec = SpringBoneSpec {
            id: "no_squash".to_string(),
            bone: "860".to_string(),
            squash_strength: 0.0,
            ..SpringBoneSpec::default()
        };
        let mut rt_zero = ActorSpringBoneRuntime::new();
        let out_zero = rt_zero.step(
            std::slice::from_ref(&zero_spec),
            &poses,
            &[(bone_id, Vec3::new(0.0, 1.5, 0.0))],
            dt,
        );
        assert!(
            out_zero[0].local_scale.is_none(),
            "local_scale must remain None when squash_strength == 0.0"
        );
        for _ in 0..10 {
            let out = rt_zero.step(std::slice::from_ref(&zero_spec), &poses, &[], dt);
            assert!(out[0].local_scale.is_none());
        }

        // When squash_strength > 0.0, impact emits volume-preserving scale, rebounds, and settles.
        let squash_spec = SpringBoneSpec {
            id: "soft_squash".to_string(),
            bone: "860".to_string(),
            squash_strength: 0.25,
            squash_freq_hz: 5.0,
            squash_damping: 0.30,
            ..SpringBoneSpec::default()
        };
        let mut rt = ActorSpringBoneRuntime::new();
        let out_hit = rt.step(
            std::slice::from_ref(&squash_spec),
            &poses,
            &[(bone_id, Vec3::new(0.0, 1.5, 0.0))],
            dt,
        );
        let [sx, sy, sz] = out_hit[0]
            .local_scale
            .expect("expected local_scale when squash_strength > 0");
        assert!(sx.is_finite() && sy.is_finite() && sz.is_finite());
        assert!(
            (0.55..=1.45).contains(&sx)
                && (0.55..=1.45).contains(&sy)
                && (0.55..=1.45).contains(&sz)
        );
        assert!(
            sy < 0.95 && sx > 1.02 && sz > 1.02,
            "expected axial compression and lateral expansion on impact, got [{sx}, {sy}, {sz}]"
        );
        let vol_hit = sx * sy * sz;
        assert!(
            (vol_hit - 1.0).abs() < 0.05,
            "expected approximate volume preservation near 1.0, got {vol_hit}"
        );

        // Track elastic stretch rebound over the next 30 frames.
        let mut max_sy = sy;
        for _ in 0..30 {
            let out = rt.step(std::slice::from_ref(&squash_spec), &poses, &[], dt);
            let [cx, cy, cz] = out[0].local_scale.unwrap();
            assert!(
                (0.55..=1.45).contains(&cx)
                    && (0.55..=1.45).contains(&cy)
                    && (0.55..=1.45).contains(&cz)
            );
            assert!(
                (cx * cy * cz - 1.0).abs() < 0.05,
                "volume drifted during rebound: [{cx}, {cy}, {cz}]"
            );
            max_sy = max_sy.max(cy);
        }
        assert!(
            max_sy > 1.005,
            "expected subtle elastic stretch rebound (sy > 1.005), got max_sy={max_sy}"
        );

        // Settle cleanly back to [1.0, 1.0, 1.0].
        let mut last_scale = [1.0; 3];
        for _ in 0..150 {
            let out = rt.step(std::slice::from_ref(&squash_spec), &poses, &[], dt);
            last_scale = out[0].local_scale.unwrap();
        }
        for c in last_scale {
            assert!(
                (c - 1.0).abs() < 1e-3,
                "expected squash scale to settle to 1.0, got {last_scale:?}"
            );
        }
        assert!(rt.channel_state(bone_id).unwrap().squash.abs() < 1e-3);

        // Teleport must reset squash oscillator cleanly to rest.
        rt.step(
            std::slice::from_ref(&squash_spec),
            &poses,
            &[(bone_id, Vec3::new(0.0, 2.0, 0.0))],
            dt,
        );
        assert!(rt.channel_state(bone_id).unwrap().squash > 0.05);
        let tp_poses = [(
            bone_id,
            TransformPod::from_glam(Vec3::new(5.0, 0.0, 0.0), Quat::IDENTITY),
        )];
        let out_tp = rt.step(std::slice::from_ref(&squash_spec), &tp_poses, &[], dt);
        let st_tp = rt.channel_state(bone_id).unwrap();
        assert!(st_tp.squash.abs() < 1e-6 && st_tp.squash_vel.abs() < 1e-6);
        assert_eq!(out_tp[0].local_scale, Some([1.0, 1.0, 1.0]));
    }

    #[test]
    fn bilateral_coupling_transfers_energy_symmetrically_and_decays_stably() {
        let spec_l = SpringBoneSpec {
            id: "glute_l".to_string(),
            bone: "@role:aux.glute_l".to_string(),
            freq_hz: 4.0,
            damping: 0.50,
            max_offset_mm: 30.0,
            max_rot_deg: 18.0,
            coupled_with: Some("@role:aux.glute_r".to_string()),
            coupling_strength: 0.75,
            ..SpringBoneSpec::default()
        };
        let spec_r = SpringBoneSpec {
            id: "glute_r".to_string(),
            bone: "@role:aux.glute_r".to_string(),
            freq_hz: 4.0,
            damping: 0.50,
            max_offset_mm: 30.0,
            max_rot_deg: 18.0,
            coupled_with: Some("@role:aux.glute_l".to_string()),
            coupling_strength: 0.75,
            ..SpringBoneSpec::default()
        };
        let id_l = resolve_bone_id(&spec_l.bone);
        let id_r = resolve_bone_id(&spec_r.bone);
        assert_ne!(id_l, id_r);

        let poses = [
            (id_l, TransformPod::IDENTITY),
            (id_r, TransformPod::IDENTITY),
        ];
        let specs_lr = [spec_l.clone(), spec_r.clone()];
        let specs_rl = [spec_r, spec_l];

        let mut rt_lr = ActorSpringBoneRuntime::new();
        let mut rt_rl = ActorSpringBoneRuntime::new();
        let dt = 1.0 / 60.0;

        let mut peak_r_y = 0.0_f32;
        let mut min_r_x = 0.0_f32;

        for step in 0..=240 {
            let impulses = if step == 0 {
                vec![(id_l, Vec3::new(0.6, 0.8, 0.0))]
            } else {
                Vec::new()
            };
            let out_lr = rt_lr.step(&specs_lr, &poses, &impulses, dt);
            let out_rl = rt_rl.step(&specs_rl, &poses, &impulses, dt);

            let tl_lr = Vec3::from_array(
                out_lr
                    .iter()
                    .find(|o| o.bone_id == id_l)
                    .unwrap()
                    .local_translation
                    .unwrap(),
            );
            let tr_lr = Vec3::from_array(
                out_lr
                    .iter()
                    .find(|o| o.bone_id == id_r)
                    .unwrap()
                    .local_translation
                    .unwrap(),
            );
            let tl_rl = Vec3::from_array(
                out_rl
                    .iter()
                    .find(|o| o.bone_id == id_l)
                    .unwrap()
                    .local_translation
                    .unwrap(),
            );
            let tr_rl = Vec3::from_array(
                out_rl
                    .iter()
                    .find(|o| o.bone_id == id_r)
                    .unwrap()
                    .local_translation
                    .unwrap(),
            );

            assert!(tl_lr.is_finite() && tr_lr.is_finite());
            assert!(
                (tl_lr - tl_rl).length() < 1e-6 && (tr_lr - tr_rl).length() < 1e-6,
                "bilateral coupling must be order-independent at step {step}"
            );

            peak_r_y = peak_r_y.max(tr_lr.y);
            min_r_x = min_r_x.min(tr_lr.x);
        }

        assert!(
            peak_r_y > 0.001,
            "expected axial +Y slosh transferred to coupled partner, got peak_r_y={peak_r_y}"
        );
        assert!(
            min_r_x < -0.0008,
            "expected mirrored lateral -X coupling from +X hit on left partner, got min_r_x={min_r_x}"
        );

        let settled_l = rt_lr.channel_state(id_l).unwrap().y.length();
        let settled_r = rt_lr.channel_state(id_r).unwrap().y.length();
        assert!(
            settled_l < 1e-3 && settled_r < 1e-3,
            "coupled pair must decay stably to rest: l={settled_l}, r={settled_r}"
        );

        // Stress-test max coupling (1.0) + low damping under severe hitching dt: zero blowup.
        let mut stress_specs = specs_lr;
        for s in &mut stress_specs {
            s.damping = 0.15;
            s.coupling_strength = 1.0;
        }
        let mut rt_stress = ActorSpringBoneRuntime::new();
        let hitch_dts = [0.004_f32, 0.25, 0.016, 0.30, 0.008, 0.15];
        for cycle in 0..10 {
            for (j, &hdt) in hitch_dts.iter().enumerate() {
                let imp = if cycle == 0 && j == 0 {
                    vec![(id_l, Vec3::new(1.5, 1.0, -0.5))]
                } else {
                    Vec::new()
                };
                let out = rt_stress.step(&stress_specs, &poses, &imp, hdt);
                for ov in &out {
                    let tr = Vec3::from_array(ov.local_translation.unwrap());
                    assert!(tr.is_finite() && tr.length() <= 0.030 + 1e-4);
                }
            }
        }
    }

    #[test]
    fn delayed_impulse_wave_fires_at_staggered_delays_and_clears_on_reset() {
        let specs = [
            SpringBoneSpec {
                id: "wave_0".to_string(),
                bone: "910".to_string(),
                ..SpringBoneSpec::default()
            },
            SpringBoneSpec {
                id: "wave_1".to_string(),
                bone: "911".to_string(),
                ..SpringBoneSpec::default()
            },
            SpringBoneSpec {
                id: "wave_2".to_string(),
                bone: "912".to_string(),
                ..SpringBoneSpec::default()
            },
        ];
        let b0 = resolve_bone_id("910");
        let b1 = resolve_bone_id("911");
        let b2 = resolve_bone_id("912");
        let poses = [
            (b0, TransformPod::IDENTITY),
            (b1, TransformPod::IDENTITY),
            (b2, TransformPod::IDENTITY),
        ];

        let mut rt = ActorSpringBoneRuntime::new();
        rt.push_delayed_impulse(b0, 0.000, Vec3::new(0.6, 0.0, 0.0));
        rt.push_delayed_impulse(b1, 0.020, Vec3::new(0.6, 0.0, 0.0));
        rt.push_delayed_impulse(b2, 0.045, Vec3::new(0.6, 0.0, 0.0));
        // Non-finite inputs must be ignored cleanly.
        rt.push_delayed_impulse(b0, f32::NAN, Vec3::new(1.0, 0.0, 0.0));
        rt.push_delayed_impulse(b0, 0.010, Vec3::splat(f32::INFINITY));
        assert_eq!(rt.pending_delayed_impulse_count(), 3);

        let dt = 0.005_f32; // 5 ms ticks -> 20 ms at step 4, 45 ms at step 9
        for step in 1..=9 {
            let out = rt.step(&specs, &poses, &[], dt);
            let d0 = Vec3::from_array(out[0].local_translation.unwrap()).length();
            let d1 = Vec3::from_array(out[1].local_translation.unwrap()).length();
            let d2 = Vec3::from_array(out[2].local_translation.unwrap()).length();

            match step {
                1 => {
                    assert!(d0 > 1e-3, "0 ms wave bone should fire on step 1, got {d0}");
                    assert!(d1 < 1e-6 && d2 < 1e-6);
                    assert_eq!(rt.pending_delayed_impulse_count(), 2);
                }
                2 | 3 => {
                    assert!(d1 < 1e-6 && d2 < 1e-6);
                    assert_eq!(rt.pending_delayed_impulse_count(), 2);
                }
                4 => {
                    assert!(d1 > 1e-3, "20 ms wave bone should fire on step 4, got {d1}");
                    assert!(d2 < 1e-6);
                    assert_eq!(rt.pending_delayed_impulse_count(), 1);
                }
                5..=8 => {
                    assert!(d2 < 1e-6);
                    assert_eq!(rt.pending_delayed_impulse_count(), 1);
                }
                9 => {
                    assert!(d2 > 1e-3, "45 ms wave bone should fire on step 9, got {d2}");
                    assert_eq!(rt.pending_delayed_impulse_count(), 0);
                }
                _ => unreachable!(),
            }
        }

        // reset() must clear both pending delayed impulses and spring channel states.
        rt.push_delayed_impulse(b0, 0.025, Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(rt.pending_delayed_impulse_count(), 1);
        rt.reset();
        assert_eq!(rt.pending_delayed_impulse_count(), 0);
        for _ in 0..10 {
            let out = rt.step(&specs, &poses, &[], dt);
            assert!(Vec3::from_array(out[0].local_translation.unwrap()).length() < 1e-6);
        }

        // Queue capacity must stay strictly bounded.
        for i in 0..80 {
            rt.push_delayed_impulse(b0, 0.1 + i as f32 * 0.01, Vec3::new(0.1, 0.0, 0.0));
        }
        assert_eq!(rt.pending_delayed_impulse_count(), MAX_DELAYED_IMPULSES);
    }

    #[test]
    fn adaptive_damping_heavily_damps_slow_drift_and_stays_lively_on_fast_impacts() {
        let z_slow = effective_damping_ratio(0.55, true, 0.05);
        let z_fast = effective_damping_ratio(0.55, true, 1.5);
        assert!(
            z_slow > z_fast + 0.15,
            "expected higher effective damping on slow drift ({z_slow}) than fast impact ({z_fast})"
        );
        assert!((effective_damping_ratio(0.55, false, 0.05) - 0.55).abs() < 1e-6);
        assert!((effective_damping_ratio(0.55, false, 1.5) - 0.55).abs() < 1e-6);

        let spec = SpringBoneSpec {
            id: "adaptive_tissue".to_string(),
            bone: "870".to_string(),
            freq_hz: 4.0,
            damping: 0.55,
            max_offset_mm: 80.0,
            max_rot_deg: 25.0,
            adaptive_damping: true,
            ..SpringBoneSpec::default()
        };
        let bone_id = resolve_bone_id("870");
        let poses = [(bone_id, TransformPod::IDENTITY)];
        let dt = 1.0 / 60.0;

        let run_case = |imp_speed: f32| -> (f32, f32) {
            let mut rt = ActorSpringBoneRuntime::new();
            let mut max_x = 0.0_f32;
            let mut min_x = 0.0_f32;
            for step in 0..120 {
                let imp = if step == 0 {
                    vec![(bone_id, Vec3::new(imp_speed, 0.0, 0.0))]
                } else {
                    Vec::new()
                };
                let out = rt.step(std::slice::from_ref(&spec), &poses, &imp, dt);
                let x = out[0].local_translation.unwrap()[0];
                assert!(x.is_finite());
                max_x = max_x.max(x);
                min_x = min_x.min(x);
            }
            (max_x / imp_speed, (-min_x) / max_x.max(1e-6))
        };

        let (norm_peak_slow, overshoot_slow) = run_case(0.05);
        let (norm_peak_fast, overshoot_fast) = run_case(1.5);

        assert!(
            norm_peak_fast > norm_peak_slow * 1.08,
            "fast impact should travel relatively further than slow drift: fast={norm_peak_fast}, slow={norm_peak_slow}"
        );
        assert!(
            overshoot_fast > overshoot_slow + 0.02,
            "fast impact should rebound more livelily than slow drift: fast={overshoot_fast}, slow={overshoot_slow}"
        );
    }

    #[test]
    fn target_role_matching_and_facial_unity_scale_invariant() {
        let unscoped = SpringBoneSpec::default();
        assert!(unscoped.matches_role(None));
        assert!(unscoped.matches_role(Some("initiator")));
        assert!(unscoped.matches_role(Some("target")));

        let scoped = SpringBoneSpec {
            id: "cheek_spring".to_string(),
            bone: "@role:face.cheek_l".to_string(),
            target_role: Some("target".to_string()),
            squash_strength: 0.45, // legacy non-zero squash must be suppressed on @role:face.*
            ..SpringBoneSpec::default()
        };
        assert!(scoped.matches_role(Some("target")));
        assert!(!scoped.matches_role(Some("initiator")));
        assert!(!scoped.matches_role(None));

        let mut rt = ActorSpringBoneRuntime::new();
        let bone_id = resolve_bone_id(&scoped.bone);
        let poses = [(SKEL_HEAD, TransformPod::IDENTITY)];
        let impulses = [(bone_id, Vec3::new(1.2, 0.0, 0.0))];
        let out = rt.step(std::slice::from_ref(&scoped), &poses, &impulses, 1.0 / 60.0);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].bone_id, bone_id);
        assert_eq!(
            out[0].local_scale, None,
            "@role:face.* spring bone must NEVER emit non-unit local_scale"
        );
    }

    #[test]
    fn xpbd_chain_constraints_preserve_rest_lengths_and_bound_bend_angles() {
        let rt = SpringBoneRuntime::new();
        let rest_lengths = [0.08_f32, 0.08, 0.08, 0.08];
        let inv_masses = [0.0_f32, 1.0, 1.0, 1.0, 1.0];
        // Start with severely over-stretched and folded chain positions (> 100 deg bend!).
        let mut positions = [
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.20, 1.0),    // stretched 2.5x along +Y
            Vec3::new(0.25, 0.15, 0.90),  // sharp fold > 90 deg
            Vec3::new(0.10, 0.35, 0.70),  // sharp reverse fold
            Vec3::new(-0.15, 0.40, 0.50), // stretched again
        ];
        let cfg = XpbdChainConfig {
            iterations: 10,
            distance_compliance: 0.0,
            bend_compliance: 0.0,
            max_bend_angle_deg: 28.0,
            node_radius_m: 0.012,
            collision_clearance_m: 0.004,
            include_all_capsules: false,
        };

        let res = rt.solve_xpbd_chain_constraints(
            &mut positions,
            &rest_lengths,
            &inv_masses,
            Some(Vec3::Y),
            &[],
            &cfg,
            1.0 / 60.0,
        );

        // Root must remain strictly pinned.
        assert_eq!(positions[0], Vec3::new(0.0, 0.0, 1.0));
        assert!(
            res.max_length_error_ratio < 0.01,
            "XPBD chain must preserve segment rest lengths within 1%, got {:.4}",
            res.max_length_error_ratio
        );
        assert!(
            res.max_bend_angle_deg <= cfg.max_bend_angle_deg + 0.5,
            "XPBD chain must clamp bend angles <= {} deg, got {:.2}",
            cfg.max_bend_angle_deg,
            res.max_bend_angle_deg
        );
        for i in 0..rest_lengths.len() {
            let actual = (positions[i + 1] - positions[i]).length();
            assert!(
                (actual - rest_lengths[i]).abs() < 1e-3,
                "segment {i} length mismatch: expected {}, got {actual}",
                rest_lengths[i]
            );
        }
    }

    #[test]
    fn xpbd_chain_projects_cleanly_outside_actor_body_volumes_and_emits_unity_scale_overrides() {
        use backlot_bridge::{EntityHandle, SkeletonMetrics};
        use crate::{manifest::PostureState, pose_eval::evaluate_actor_rig_pose};

        let skel = SkeletonMetrics::preset_average();
        let rig = evaluate_actor_rig_pose(
            "target",
            EntityHandle::new(10, 1),
            TransformPod::IDENTITY,
            skel,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        let vol = ActorBodyVolume::from_rig_pose(&rig, skel);
        let pelvis_center = Vec3::from_array(vol.pelvis.center);
        let thigh_mid = 0.5
            * (Vec3::from_array(vol.l_thigh.start) + Vec3::from_array(vol.l_thigh.end));

        // Chain anchored just outside pelvis, with interior nodes penetrating pelvis & left thigh.
        let root = pelvis_center + Vec3::new(0.0, vol.pelvis.radii[1] + 0.025, 0.02);
        let mut positions = [
            root,
            pelvis_center,                                // deeply inside pelvis ellipsoid!
            0.5 * (pelvis_center + thigh_mid),            // inside lower pelvis / hip!
            thigh_mid,                                    // deeply inside left thigh capsule!
        ];
        let rest_lengths = [0.09_f32, 0.09, 0.09];
        let inv_masses = [0.0_f32, 1.0, 1.0, 1.0];
        let cfg = XpbdChainConfig {
            iterations: 8,
            distance_compliance: 0.0,
            bend_compliance: 0.0,
            max_bend_angle_deg: 45.0,
            node_radius_m: 0.015,
            collision_clearance_m: 0.005,
            include_all_capsules: false,
        };

        let mut rt = SpringBoneRuntime::new();
        let res = rt.solve_xpbd_chain_constraints(
            &mut positions,
            &rest_lengths,
            &inv_masses,
            None,
            &[&vol],
            &cfg,
            1.0 / 60.0,
        );
        assert!(res.collision_projections > 0);
        assert_eq!(positions[0], root);

        // Every mobile node must now lie strictly outside pelvis, belly, chest ellipsoids and both thighs.
        for (idx, &p) in positions.iter().enumerate().skip(1) {
            assert!(p.is_finite());
            let node_cap = OrientedCapsule {
                start: p.to_array(),
                end: p.to_array(),
                radius: cfg.node_radius_m,
            };
            for (name, ell) in vol.ellipsoids() {
                let c = capsule_vs_ellipsoid(&node_cap, ell);
                assert!(
                    c.signed_distance_m >= -1e-3,
                    "node {idx} still penetrates {name}: sd={:.5}m",
                    c.signed_distance_m
                );
            }
            for (name, cap) in [("l_thigh", &vol.l_thigh), ("r_thigh", &vol.r_thigh)] {
                let c = capsule_vs_capsule(&node_cap, cap);
                assert!(
                    c.signed_distance_m >= -1e-3,
                    "node {idx} still penetrates {name}: sd={:.5}m",
                    c.signed_distance_m
                );
            }
        }

        // Also test full step_xpbd_chain producing BonePoseOverrides with local_scale: None.
        let specs = [
            SpringBoneSpec {
                id: "tail_0".into(),
                bone: "TAIL_01".into(),
                gravity_bias: [0.0, -3.0, -4.0],
                ..Default::default()
            },
            SpringBoneSpec {
                id: "tail_1".into(),
                bone: "TAIL_02".into(),
                gravity_bias: [0.0, -3.0, -4.0],
                ..Default::default()
            },
            SpringBoneSpec {
                id: "tail_2".into(),
                bone: "TAIL_03".into(),
                gravity_bias: [0.0, -3.0, -4.0],
                ..Default::default()
            },
        ];
        let poses = [
            (
                resolve_bone_id("TAIL_01"),
                TransformPod::from_glam(root, Quat::IDENTITY),
            ),
            (
                resolve_bone_id("TAIL_02"),
                TransformPod::from_glam(root + Vec3::new(0.0, 0.08, -0.06), Quat::IDENTITY),
            ),
            (
                resolve_bone_id("TAIL_03"),
                TransformPod::from_glam(root + Vec3::new(0.0, 0.14, -0.14), Quat::IDENTITY),
            ),
        ];
        let (ovs, step_res) = rt.step_xpbd_chain(
            &specs,
            &poses,
            &[(resolve_bone_id("TAIL_02"), Vec3::new(0.0, -2.5, 0.0))],
            &[&vol],
            &cfg,
            1.0 / 60.0,
        );
        assert_eq!(ovs.len(), 2);
        assert!(step_res.max_length_error_ratio.is_finite());
        for ov in &ovs {
            assert_eq!(ov.local_scale, None, "XPBD chain must NEVER emit non-unit local_scale");
            let q = Quat::from_array(ov.local_rotation.unwrap());
            assert!(q.is_finite() && (q.length() - 1.0).abs() < 1e-4);
        }
    }
}
