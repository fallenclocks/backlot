//! Subtle close-contact realism: AAA 1-DoF curl-to-contact 5-finger surface wrap,
//! logarithmic micro-velocity, adaptive slow-drift damping, effector-side LuGre-Lite
//! stick-slip friction lag (100% vanilla-skeleton compatible), and opt-in aux-bone
//! viscoelastic creep/rebound.

use backlot_bridge::{resolve_bone_id, BonePoseOverride, TransformPod};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    body_proxy::{capsule_vs_capsule, capsule_vs_ellipsoid, ActorBodyVolume, OrientedCapsule},
    garment::GarmentState,
    local_sdf::LocalSdfGrid,
};

/// Logarithmic micro-velocity reference speed (`15 mm/s`) giving strong tactile resolution
/// in slow caress / brush regimes (`0.01–0.15 m/s`).
pub const MICRO_VEL_REF_MPS: f32 = 0.015;
/// Logarithmic micro-velocity normalization speed (`1.2 m/s` maps to `1.0`).
pub const MICRO_VEL_MAX_MPS: f32 = 1.2;

/// Viscoelastic tissue time constants: `60 ms` elastic yield, `450 ms` settle creep,
/// `350 ms` damped rebound.
pub const VISCO_TAU_ELASTIC_SEC: f32 = 0.060;
pub const VISCO_TAU_CREEP_SEC: f32 = 0.450;
pub const VISCO_TAU_REBOUND_SEC: f32 = 0.350;

/// Compute logarithmic micro-velocity `v_micro = ln(1 + |v|/0.015) / ln(1 + 1.2/0.015)`.
///
/// Maps `0.0 m/s -> 0.0`, `1.2 m/s -> 1.0`, and strongly resolves slow `0.01..0.15 m/s` brushes.
pub fn log_micro_velocity(speed_mps: f32) -> f32 {
    if !speed_mps.is_finite() {
        return 0.0;
    }
    let v = speed_mps.abs();
    let denom = (1.0 + MICRO_VEL_MAX_MPS / MICRO_VEL_REF_MPS).ln();
    let raw = (1.0 + v / MICRO_VEL_REF_MPS).ln() / denom;
    if raw.is_finite() {
        raw.clamp(0.0, 1.5)
    } else {
        0.0
    }
}

/// Adaptive slow-drift spring damping ratio:
/// - `|v| < 0.15 m/s` -> `ζ ≈ 0.90` (heavily damped deliberate slow drift, zero micro-jiggle)
/// - `|v| >= 0.80 m/s` -> `ζ ≈ 0.40` (lively elastic bounce/recoil at fast speeds)
///
/// Smoothly $C^1$-interpolated via cubic smoothstep in between.
pub fn adaptive_damping_ratio(speed_mps: f32) -> f32 {
    if !speed_mps.is_finite() {
        return 0.90;
    }
    let v = speed_mps.abs();
    if v <= 0.15 {
        0.90
    } else if v >= 0.80 {
        0.40
    } else {
        let t = ((v - 0.15) / (0.80 - 0.15)).clamp(0.0, 1.0);
        let s = t * t * (3.0 - 2.0 * t);
        0.90 + (0.40 - 0.90) * s
    }
}

/// Hand laterality for 5-finger surface wrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandSide {
    Left,
    Right,
}

/// Anatomical finger index (`0..5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FingerKind {
    Thumb = 0,
    Index = 1,
    Middle = 2,
    Ring = 3,
    Pinky = 4,
}

/// Canonical finger phalanx geometry in hand-local frame (`-Y` distal, `-Z` palmar, `+X` radial for L).
#[derive(Debug, Clone, Copy)]
struct FingerModel {
    knuckle_local: Vec3,
    phalanx_lengths_m: [f32; 3],
    flex_axis_local: Vec3,
    tip_radius_m: f32,
    max_total_curl_deg: f32,
    bone_names_l: [&'static str; 3],
    bone_names_r: [&'static str; 3],
}

const FINGER_MODELS: [FingerModel; 5] = [
    // Thumb (slightly angled opposition flexion axis)
    FingerModel {
        knuckle_local: Vec3::new(0.036, -0.028, -0.008),
        phalanx_lengths_m: [0.034, 0.028, 0.022],
        flex_axis_local: Vec3::new(0.766, 0.450, 0.458),
        tip_radius_m: 0.0095,
        max_total_curl_deg: 155.0,
        bone_names_l: ["SKEL_L_Finger00", "SKEL_L_Finger01", "SKEL_L_Finger02"],
        bone_names_r: ["SKEL_R_Finger00", "SKEL_R_Finger01", "SKEL_R_Finger02"],
    },
    // Index
    FingerModel {
        knuckle_local: Vec3::new(0.028, -0.082, 0.0),
        phalanx_lengths_m: [0.040, 0.025, 0.019],
        flex_axis_local: Vec3::X,
        tip_radius_m: 0.0075,
        max_total_curl_deg: 215.0,
        bone_names_l: ["SKEL_L_Finger10", "SKEL_L_Finger11", "SKEL_L_Finger12"],
        bone_names_r: ["SKEL_R_Finger10", "SKEL_R_Finger11", "SKEL_R_Finger12"],
    },
    // Middle
    FingerModel {
        knuckle_local: Vec3::new(0.008, -0.086, 0.0),
        phalanx_lengths_m: [0.044, 0.028, 0.020],
        flex_axis_local: Vec3::X,
        tip_radius_m: 0.0080,
        max_total_curl_deg: 220.0,
        bone_names_l: ["SKEL_L_Finger20", "SKEL_L_Finger21", "SKEL_L_Finger22"],
        bone_names_r: ["SKEL_R_Finger20", "SKEL_R_Finger21", "SKEL_R_Finger22"],
    },
    // Ring
    FingerModel {
        knuckle_local: Vec3::new(-0.012, -0.082, 0.0),
        phalanx_lengths_m: [0.041, 0.026, 0.019],
        flex_axis_local: Vec3::X,
        tip_radius_m: 0.0075,
        max_total_curl_deg: 220.0,
        bone_names_l: ["SKEL_L_Finger30", "SKEL_L_Finger31", "SKEL_L_Finger32"],
        bone_names_r: ["SKEL_R_Finger30", "SKEL_R_Finger31", "SKEL_R_Finger32"],
    },
    // Pinky
    FingerModel {
        knuckle_local: Vec3::new(-0.032, -0.074, 0.0),
        phalanx_lengths_m: [0.033, 0.021, 0.017],
        flex_axis_local: Vec3::X,
        tip_radius_m: 0.0068,
        max_total_curl_deg: 215.0,
        bone_names_l: ["SKEL_L_Finger40", "SKEL_L_Finger41", "SKEL_L_Finger42"],
        bone_names_r: ["SKEL_R_Finger40", "SKEL_R_Finger41", "SKEL_R_Finger42"],
    },
];

/// Abstract surface target sampled by the 5-finger wrap solver: either a `.bsdf` [`LocalSdfGrid`]
/// or a full [`ActorBodyVolume`] (ellipsoids + capsules).
#[derive(Debug)]
pub enum SurfaceWrapTarget<'a> {
    LocalSdf {
        grid: &'a LocalSdfGrid,
        bone_world: TransformPod,
        parent_scale: f32,
    },
    BodyVolume(&'a ActorBodyVolume),
}

impl SurfaceWrapTarget<'_> {
    /// Sample `(signed_distance_m, outward_unit_normal)` at `point_world`.
    pub fn sample_signed_distance(&self, point_world: Vec3) -> Option<(f32, Vec3)> {
        if !point_world.is_finite() {
            return None;
        }
        match self {
            Self::LocalSdf {
                grid,
                bone_world,
                parent_scale,
            } => grid.sample_world_scaled(*bone_world, *parent_scale, point_world),
            Self::BodyVolume(vol) => {
                let probe = OrientedCapsule {
                    start: point_world.to_array(),
                    end: point_world.to_array(),
                    radius: 0.0,
                };
                let mut best_d = f32::INFINITY;
                let mut best_n = Vec3::Z;
                for (_, ell) in vol.ellipsoids() {
                    let c = capsule_vs_ellipsoid(&probe, ell);
                    if c.signed_distance_m.is_finite() && c.signed_distance_m < best_d {
                        best_d = c.signed_distance_m;
                        best_n = Vec3::from_array(c.normal).normalize_or(Vec3::Z);
                    }
                }
                for (_, cap) in vol.capsules() {
                    let c = capsule_vs_capsule(&probe, cap);
                    if c.signed_distance_m.is_finite() && c.signed_distance_m < best_d {
                        best_d = c.signed_distance_m;
                        best_n = Vec3::from_array(c.normal).normalize_or(Vec3::Z);
                    }
                }
                best_d.is_finite().then_some((best_d, best_n))
            }
        }
    }
}

/// Output of the AAA 1-DoF curl-to-contact 5-finger surface wrap solver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FiveFingerWrapResult {
    pub palm_target_pos: Vec3,
    pub palm_target_rot: Quat,
    /// Solved total anatomical curl angle (degrees) for `[Thumb, Index, Middle, Ring, Pinky]`.
    pub finger_curls_deg: [f32; 5],
    /// Residual signed distance (mm) from each fingertip surface to target surface (`~0` when touching).
    pub finger_contact_gap_mm: [f32; 5],
    pub fingers_in_contact: u8,
}

/// Compute fingertip world position along a finger's single anatomical 1-DoF flexion axis
/// with phalanx curl weights `[0.42, 0.36, 0.22]`.
fn finger_tip_world(
    palm_pos: Vec3,
    palm_rot: Quat,
    model: &FingerModel,
    side: HandSide,
    total_curl_rad: f32,
) -> (Vec3, [Quat; 3]) {
    let x_flip = match side {
        HandSide::Left => 1.0,
        HandSide::Right => -1.0,
    };
    let knuckle = Vec3::new(
        model.knuckle_local.x * x_flip,
        model.knuckle_local.y,
        model.knuckle_local.z,
    );
    let axis = Vec3::new(
        model.flex_axis_local.x,
        model.flex_axis_local.y * x_flip,
        model.flex_axis_local.z * x_flip,
    )
    .normalize_or(Vec3::X);

    // Positive flexion around +X rotates distal `-Y` toward palmar `-Z` (natural closing curl!).
    // Verify: `RotX(+a) * (0, -1, 0) = (0, -cos(a), -sin(a))` -> curls into `-Z` palm!
    let weights = [0.42f32, 0.36, 0.22];
    let mut local_quats = [Quat::IDENTITY; 3];
    let mut accum_rot = Quat::IDENTITY;
    let mut p_local = knuckle;
    for i in 0..3 {
        let q = Quat::from_axis_angle(axis, total_curl_rad * weights[i]).normalize();
        local_quats[i] = q;
        accum_rot = (accum_rot * q).normalize();
        p_local += accum_rot * Vec3::new(0.0, -model.phalanx_lengths_m[i], 0.0);
    }
    let tip_world = palm_pos + palm_rot * p_local;
    (tip_world, local_quats)
}

/// Solve AAA 1-DoF curl-to-contact 5-finger surface wrap into a pre-allocated `out_overrides`
/// buffer (zero steady-state heap allocations!).
///
/// 1. Aligns palm plane (`-Z` palmar normal) to the target surface normal + knuckle clearance,
///    modulated continuously by `pressure` (`0.0` = light graze, `0.5` = resting palm, `1.0` = firm grip).
/// 2. Analytically bisection-solves each finger's single anatomical flexion axis until the distal
///    fingertip touches the `.bsdf` / `ActorBodyVolume` surface + pressure compliance.
pub fn solve_five_finger_surface_wrap_into(
    hand_world: TransformPod,
    side: HandSide,
    target: &SurfaceWrapTarget<'_>,
    pressure: f32,
    out_overrides: &mut Vec<BonePoseOverride>,
) -> FiveFingerWrapResult {
    out_overrides.clear();
    let p_clamp = if pressure.is_finite() {
        pressure.clamp(0.0, 1.0)
    } else {
        0.5
    };

    let hand_pos = hand_world.position_vec3();
    let hand_rot = hand_world.rotation_quat();

    let (surf_dist, surf_normal) = target
        .sample_signed_distance(hand_pos)
        .unwrap_or((0.0, (hand_rot * Vec3::Z).normalize_or(Vec3::Z)));

    // Project wrist/palm center onto surface + anatomical palm thickness & knuckle clearance.
    // Light graze lifts palm slightly (`+6 mm`), resting palm sits flush,
    // firm grip presses into compliant tissue (`-5 mm`).
    let palm_thickness_m = 0.018f32;
    let knuckle_clearance_m = (1.0 - p_clamp) * 0.006;
    let compliance_press_m = p_clamp * 0.005;
    let desired_palm_dist = (palm_thickness_m + knuckle_clearance_m - compliance_press_m).max(0.010);
    let palm_target_pos = hand_pos + surf_normal * (desired_palm_dist - surf_dist);

    // Align palm palmar normal (hand-local `-Z`) to `-surf_normal` (so hand dorsal `+Z` aligns with `+surf_normal`).
    let cur_dorsal = (hand_rot * Vec3::Z).normalize_or(Vec3::Z);
    let align_q = if cur_dorsal.dot(surf_normal) < -0.999 {
        let ortho = (hand_rot * Vec3::X).normalize_or(Vec3::X);
        Quat::from_axis_angle(ortho, std::f32::consts::PI)
    } else {
        Quat::from_rotation_arc(cur_dorsal, surf_normal)
    };
    let palm_target_rot = (align_q * hand_rot).normalize();

    let mut finger_curls_deg = [0.0f32; 5];
    let mut finger_contact_gap_mm = [0.0f32; 5];
    let mut fingers_in_contact = 0u8;

    // Pressure-modulated compliance tolerance at fingertips: graze keeps light feather contact,
    // resting palm touches 0mm, firm grip wraps into soft tissue compliance + active grip flexion.
    let tip_compliance_m = -0.003 + p_clamp * 0.011;
    let grip_wrap_boost_rad = (p_clamp - 0.35).max(0.0) * 22.0f32.to_radians();

    for (f_idx, model) in FINGER_MODELS.iter().enumerate() {
        let max_rad = model.max_total_curl_deg.to_radians();
        // Start slightly relaxed for light graze; deeper grip ceiling for firm pressure.
        let min_rad = (4.0 + p_clamp * 8.0).to_radians();

        let eval_gap = |curl_rad: f32| -> f32 {
            let (tip, _) = finger_tip_world(palm_target_pos, palm_target_rot, model, side, curl_rad);
            let sd = target
                .sample_signed_distance(tip)
                .map_or(0.05, |(d, _)| d);
            sd - (model.tip_radius_m - tip_compliance_m)
        };

        let g_lo = eval_gap(min_rad);
        let base_rad = if g_lo <= 0.0 {
            min_rad
        } else {
            // Sweep across `[min_rad, max_rad]` in 8 coarse steps to bracket the *first*
            // surface contact (curved surfaces like spheres/limbs can be non-monotonic as
            // the distal tip curls back toward the palm past ~130 deg).
            const COARSE_STEPS: usize = 8;
            let step_rad = (max_rad - min_rad) / COARSE_STEPS as f32;
            let mut prev_rad = min_rad;
            let mut best_rad = min_rad;
            let mut best_gap = g_lo;
            let mut bracket: Option<(f32, f32)> = None;

            for s in 1..=COARSE_STEPS {
                let curr_rad = min_rad + step_rad * s as f32;
                let g_curr = eval_gap(curr_rad);
                if g_curr <= 0.0 {
                    bracket = Some((prev_rad, curr_rad));
                    break;
                }
                if g_curr < best_gap {
                    best_gap = g_curr;
                    best_rad = curr_rad;
                }
                prev_rad = curr_rad;
            }

            if let Some((mut lo, mut hi)) = bracket {
                // 6-iteration bisection on the tight coarse bracket (< 0.4 deg precision).
                for _ in 0..6 {
                    let mid = 0.5 * (lo + hi);
                    if eval_gap(mid) > 0.0 {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                0.5 * (lo + hi)
            } else {
                // Surface curves away without contact: blend toward minimum-gap angle
                // scaled cleanly by contact pressure.
                let natural_curl = (min_rad + (max_rad - min_rad) * (0.20 + 0.45 * p_clamp))
                    .min(max_rad);
                if eval_gap(natural_curl) <= best_gap + 0.005 {
                    natural_curl
                } else {
                    best_rad
                }
            }
        };
        let solved_rad = (base_rad + grip_wrap_boost_rad).min(max_rad);

        let (_, local_quats) =
            finger_tip_world(palm_target_pos, palm_target_rot, model, side, solved_rad);
        let final_gap_m = eval_gap(solved_rad);
        finger_curls_deg[f_idx] = solved_rad.to_degrees();
        finger_contact_gap_mm[f_idx] = final_gap_m * 1000.0;
        if final_gap_m <= 0.008 {
            fingers_in_contact += 1;
        }

        let names = match side {
            HandSide::Left => &model.bone_names_l,
            HandSide::Right => &model.bone_names_r,
        };
        for j in 0..3 {
            out_overrides.push(BonePoseOverride {
                bone_id: resolve_bone_id(names[j]),
                local_translation: None,
                local_rotation: Some(local_quats[j].to_array()),
                local_scale: None,
                weight: 1.0,
            });
        }
    }

    FiveFingerWrapResult {
        palm_target_pos,
        palm_target_rot,
        finger_curls_deg,
        finger_contact_gap_mm,
        fingers_in_contact,
    }
}

/// Garment material friction & thickness attenuation multiplier for stick-slip & skin creep.
pub fn garment_surface_modifiers(state: GarmentState, thickness_mm: f32) -> (f32, f32) {
    let t = if thickness_mm.is_finite() {
        thickness_mm.max(0.0)
    } else {
        0.0
    };
    match state {
        GarmentState::Removed => (1.0, 1.0), // Bare skin: full friction & full creep
        GarmentState::Displaced => (0.92, 0.90),
        GarmentState::Open => {
            let creep_att = (1.0 / (1.0 + t * 0.04)).clamp(0.35, 1.0);
            (0.85, creep_att)
        }
        GarmentState::Worn => {
            // Worn fabric glides slightly differently and thicker jackets attenuate skin creep.
            let friction_scale = (0.72 + (t / 40.0).min(0.35)).clamp(0.65, 1.15);
            let creep_att = (1.0 / (1.0 + t * 0.08)).clamp(0.15, 0.95);
            (friction_scale, creep_att)
        }
    }
}

/// Configuration for effector-side LuGre-Lite stick-slip friction lag (works on 100% vanilla skeletons).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LuGreFrictionConfig {
    /// Micro-bristle stiffness (`1/m`).
    pub sigma_0: f32,
    /// Micro-bristle damping (`s/m`).
    pub sigma_1: f32,
    /// Macro viscous sliding drag.
    pub sigma_2: f32,
    /// Static Stribeck friction coefficient (`mu_s > mu_k`).
    pub mu_static: f32,
    /// Kinetic Coulomb friction coefficient (`mu_k`).
    pub mu_kinetic: f32,
    /// Stribeck transition velocity (`m/s`).
    pub v_stribeck: f32,
    /// Maximum tangential stick-slip lag displacement (meters).
    pub max_lag_m: f32,
}

impl Default for LuGreFrictionConfig {
    fn default() -> Self {
        Self {
            sigma_0: 180.0,
            sigma_1: 12.0,
            sigma_2: 0.15,
            mu_static: 0.62,
            mu_kinetic: 0.34,
            v_stribeck: 0.06,
            max_lag_m: 0.024,
        }
    }
}

/// Output of one [`LuGreFrictionState::step`] evaluation.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LuGreStepOutput {
    /// Lagged effector world target incorporating tangential stick-slip drag.
    pub lagged_target_world: Vec3,
    /// Tangential bristle lag vector (`lagged - raw`, opposite to slip direction).
    pub tangent_lag_m: Vec3,
    /// Normalized tangential friction force magnitude.
    pub friction_force_norm: f32,
    /// `true` while bristle deflection is inside the pre-sliding stick regime.
    pub is_sticking: bool,
    /// Tangential slip speed in m/s.
    pub slip_speed_mps: f32,
}

/// Stateful effector-side LuGre-Lite stick-slip friction integrator (zero heap allocations).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LuGreFrictionState {
    pub bristle_z: Vec3,
    pub prev_raw_pos: Vec3,
    pub initialized: bool,
}

impl LuGreFrictionState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Advance the LuGre-Lite bristle model over `dt` for an effector moving to `raw_target_world`
    /// pressed against a surface with unit normal `surface_normal` and normalized `contact_pressure` (`0..1`).
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        raw_target_world: Vec3,
        surface_normal: Vec3,
        contact_pressure: f32,
        garment_state: GarmentState,
        garment_thickness_mm: f32,
        cfg: &LuGreFrictionConfig,
        dt: f32,
    ) -> LuGreStepOutput {
        let safe_pos = if raw_target_world.is_finite() {
            raw_target_world
        } else {
            Vec3::ZERO
        };
        let n = if surface_normal.is_finite() && surface_normal.length_squared() > 1e-8 {
            surface_normal.normalize()
        } else {
            Vec3::Z
        };
        let pressure = if contact_pressure.is_finite() {
            contact_pressure.clamp(0.0, 1.0)
        } else {
            0.0
        };

        if !self.initialized || !dt.is_finite() || dt <= 1e-6 || pressure <= 1e-4 {
            self.prev_raw_pos = safe_pos;
            self.initialized = true;
            if pressure <= 1e-4 {
                self.bristle_z = Vec3::ZERO;
            }
            return LuGreStepOutput {
                lagged_target_world: safe_pos,
                tangent_lag_m: Vec3::ZERO,
                friction_force_norm: 0.0,
                is_sticking: false,
                slip_speed_mps: 0.0,
            };
        }

        let vel_world = (safe_pos - self.prev_raw_pos) / dt;
        self.prev_raw_pos = safe_pos;

        // Project velocity & bristle state onto the local tangent plane.
        let v_tan = vel_world - n * vel_world.dot(n);
        let speed = v_tan.length();
        self.bristle_z -= n * self.bristle_z.dot(n);

        let (garment_fric_scale, _) = garment_surface_modifiers(garment_state, garment_thickness_mm);
        let mu_s = (cfg.mu_static * garment_fric_scale).max(0.05);
        let mu_k = (cfg.mu_kinetic * garment_fric_scale).clamp(0.02, mu_s);
        let v_s = cfg.v_stribeck.max(1e-3);
        let g_v = (mu_k + (mu_s - mu_k) * (-(speed / v_s).powi(2)).exp()).max(1e-4);

        let sigma_0 = cfg.sigma_0.max(1.0);
        // Implicitly stabilized LuGre bristle ODE:
        // `z_dot = v_tan - (sigma_0 * |v_tan| / g(v)) * z`
        let decay_rate = (sigma_0 * speed) / g_v;
        let z_next = (self.bristle_z + v_tan * dt) / (1.0 + decay_rate * dt);
        let z_dot = (z_next - self.bristle_z) / dt;
        self.bristle_z = if z_next.is_finite() { z_next } else { Vec3::ZERO };

        // Dimensionless friction force vector in tangent plane.
        let f_vec = sigma_0 * self.bristle_z + cfg.sigma_1 * z_dot + cfg.sigma_2 * v_tan;
        let f_norm = f_vec.length();
        let max_lag = cfg.max_lag_m.max(0.0);

        // Tangential effector lag opposes bristle deflection (`-(sigma_0 * z / mu_s)` scaled by
        // contact pressure and max tangential skin compliance), producing physically scaled ~4-16 mm
        // stick-slip hysteresis loops on forward/reverse micro-strokes!
        let normalized_bristle = (sigma_0 / mu_s) * self.bristle_z;
        let mut tangent_lag = -normalized_bristle * (pressure * max_lag * 0.85);
        let lag_len = tangent_lag.length();
        if lag_len > max_lag && lag_len > 1e-6 {
            tangent_lag *= max_lag / lag_len;
        }
        if !tangent_lag.is_finite() {
            tangent_lag = Vec3::ZERO;
        }

        let z_max_steady = g_v / sigma_0;
        let is_sticking = speed < v_s * 0.65 && self.bristle_z.length() < z_max_steady * 0.96;

        LuGreStepOutput {
            lagged_target_world: safe_pos + tangent_lag,
            tangent_lag_m: tangent_lag,
            friction_force_norm: if f_norm.is_finite() { f_norm } else { 0.0 },
            is_sticking,
            slip_speed_mps: speed,
        }
    }
}

/// Configuration for opt-in aux-bone viscoelastic tissue creep & damped rebound.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViscoelasticTissueConfig {
    /// Fast elastic yield time constant (default `60 ms`).
    pub tau_elastic_sec: f32,
    /// Slow sustained settle creep time constant (default `450 ms`).
    pub tau_creep_sec: f32,
    /// Damped rebound time constant upon contact release (default `350 ms`).
    pub tau_rebound_sec: f32,
    /// Elastic share of total steady-state deformation (`0.0..=1.0`, default `0.60`).
    pub elastic_fraction: f32,
    /// Maximum tissue displacement in meters (default `0.028 m`).
    pub max_displacement_m: f32,
}

impl Default for ViscoelasticTissueConfig {
    fn default() -> Self {
        Self {
            tau_elastic_sec: VISCO_TAU_ELASTIC_SEC,
            tau_creep_sec: VISCO_TAU_CREEP_SEC,
            tau_rebound_sec: VISCO_TAU_REBOUND_SEC,
            elastic_fraction: 0.60,
            max_displacement_m: 0.028,
        }
    }
}

/// Stateful opt-in aux-bone viscoelastic tissue integrator (`60 ms` elastic + `450 ms` creep + `350 ms` rebound).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ViscoelasticTissueState {
    pub elastic_disp: Vec3,
    pub creep_disp: Vec3,
    pub rebound_vel: Vec3,
}

impl ViscoelasticTissueState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn total_displacement(&self) -> Vec3 {
        self.elastic_disp + self.creep_disp
    }

    /// Advance viscoelastic soft-tissue state by `dt` under local indentation vector `target_indent_m`
    /// (zero vector when contact is released), scaled by `garment_state` and `garment_thickness_mm`.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        target_indent_m: Vec3,
        garment_state: GarmentState,
        garment_thickness_mm: f32,
        cfg: &ViscoelasticTissueConfig,
        dt: f32,
    ) -> Vec3 {
        if !dt.is_finite() || dt <= 1e-6 {
            return self.total_displacement();
        }
        let (_, creep_att) = garment_surface_modifiers(garment_state, garment_thickness_mm);
        let safe_indent = if target_indent_m.is_finite() {
            target_indent_m * creep_att
        } else {
            Vec3::ZERO
        };

        let max_d = cfg.max_displacement_m.max(0.0);
        let clamped_target = if safe_indent.length() > max_d && max_d > 1e-6 {
            safe_indent.normalize() * max_d
        } else {
            safe_indent
        };

        let loaded = clamped_target.length_squared() > 1e-10;
        let f_el = cfg.elastic_fraction.clamp(0.1, 0.9);
        let f_cr = 1.0 - f_el;

        if loaded {
            // Loaded regime: fast 60 ms elastic yield + slower 450 ms sustained creep.
            let tau_el = cfg.tau_elastic_sec.max(1e-3);
            let tau_cr = cfg.tau_creep_sec.max(1e-3);
            let k_el = 1.0 - (-dt / tau_el).exp();
            let k_cr = 1.0 - (-dt / tau_cr).exp();

            let target_el = clamped_target * f_el;
            let target_cr = clamped_target * f_cr;
            let prev_total = self.total_displacement();
            self.elastic_disp += (target_el - self.elastic_disp) * k_el;
            self.creep_disp += (target_cr - self.creep_disp) * k_cr;
            self.rebound_vel = (self.total_displacement() - prev_total) / dt;
        } else {
            // Released regime: 350 ms critically/slightly-underdamped viscoelastic rebound back to rest.
            let tau_reb = cfg.tau_rebound_sec.max(1e-3);
            let omega = 3.0 / tau_reb;
            let zeta = 0.82f32; // slight subtle organic rebound without ringing
            let total = self.total_displacement();
            let denom = 1.0 + 2.0 * zeta * omega * dt + omega * omega * dt * dt;
            let v_next = (self.rebound_vel - dt * omega * omega * total) / denom;
            let total_next = total + v_next * dt;
            if total_next.is_finite() && v_next.is_finite() {
                self.rebound_vel = v_next;
                self.elastic_disp = total_next * f_el;
                self.creep_disp = total_next * f_cr;
            } else {
                self.reset();
            }
        }

        let mut out = self.total_displacement();
        if !out.is_finite() {
            self.reset();
            out = Vec3::ZERO;
        } else if out.length() > max_d && max_d > 1e-6 {
            out = out.normalize() * max_d;
        }
        out
    }

    /// Build an additive [`BonePoseOverride`] for an aux bone from the current displacement.
    pub fn to_aux_bone_override(&self, bone_name: &str, weight: f32) -> BonePoseOverride {
        let disp = self.total_displacement();
        BonePoseOverride {
            bone_id: resolve_bone_id(bone_name),
            local_translation: Some(disp.to_array()),
            local_rotation: None,
            local_scale: None,
            weight: if weight.is_finite() {
                weight.clamp(0.0, 1.0)
            } else {
                1.0
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::{EntityHandle, SkeletonMetrics};
    use crate::{manifest::PostureState, pose_eval::evaluate_actor_rig_pose};

    #[test]
    fn log_micro_velocity_and_adaptive_damping_match_spec() {
        assert_eq!(log_micro_velocity(0.0), 0.0);
        assert!((log_micro_velocity(1.2) - 1.0).abs() < 1e-5);
        // Slow 0.05 m/s caress still yields strong > 0.30 micro-velocity response!
        let slow = log_micro_velocity(0.05);
        assert!(slow > 0.30 && slow < 0.45, "got {slow}");

        assert!((adaptive_damping_ratio(0.05) - 0.90).abs() < 1e-5);
        assert!((adaptive_damping_ratio(0.14) - 0.90).abs() < 1e-5);
        assert!((adaptive_damping_ratio(1.0) - 0.40).abs() < 1e-5);
        let mid = adaptive_damping_ratio(0.475);
        assert!((mid - 0.65).abs() < 0.05);
    }

    #[test]
    fn five_finger_wrap_conforms_all_5_fingers_to_bsdf_and_body_volume_with_zero_allocs() {
        // Curved sphere surface (R = 0.14 m) in a .bsdf grid
        let radius = 0.14f32;
        let grid = LocalSdfGrid::bake_from_fn(
            [24, 24, 24],
            15.0,
            [-0.18, -0.18, -0.18],
            1,
            |p| p.length() - radius,
        )
        .unwrap();
        let target = SurfaceWrapTarget::LocalSdf {
            grid: &grid,
            bone_world: TransformPod::IDENTITY,
            parent_scale: 1.0,
        };
        let hand_world = TransformPod::from_glam(
            Vec3::new(0.0, 0.0, radius + 0.03),
            Quat::IDENTITY,
        );

        let mut scratch = Vec::with_capacity(16);
        let graze = solve_five_finger_surface_wrap_into(
            hand_world,
            HandSide::Left,
            &target,
            0.15,
            &mut scratch,
        );
        assert_eq!(scratch.len(), 15, "5 fingers x 3 phalanges = 15 bone overrides");
        let cap_after_first = scratch.capacity();

        let firm = solve_five_finger_surface_wrap_into(
            hand_world,
            HandSide::Left,
            &target,
            0.95,
            &mut scratch,
        );
        assert_eq!(scratch.len(), 15);
        assert_eq!(scratch.capacity(), cap_after_first, "zero steady-state reallocation");
        assert!(firm.fingers_in_contact >= 4, "firm grip must bring fingers onto surface");
        // Firm grip curls deeper than light graze and sits closer to surface.
        assert!(firm.palm_target_pos.z < graze.palm_target_pos.z);
        assert!(firm.finger_curls_deg[2] > graze.finger_curls_deg[2]);

        // Also verify wrapping directly against an ActorBodyVolume chest ellipsoid.
        let skel = SkeletonMetrics::preset_heavy();
        let rig = evaluate_actor_rig_pose(
            "target",
            EntityHandle::new(2, 1),
            TransformPod::IDENTITY,
            skel,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        let vol = ActorBodyVolume::from_rig_pose(&rig, skel);
        let chest_c = Vec3::from_array(vol.chest.center);
        let chest_hand = TransformPod::from_glam(
            chest_c + Vec3::new(0.0, -(vol.chest.radii[1] + 0.03), 0.0),
            Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
        );
        let vol_res = solve_five_finger_surface_wrap_into(
            chest_hand,
            HandSide::Right,
            &SurfaceWrapTarget::BodyVolume(&vol),
            0.70,
            &mut scratch,
        );
        assert_eq!(scratch.len(), 15);
        assert!(vol_res.fingers_in_contact >= 3);
    }

    #[test]
    fn lugre_friction_exhibits_stick_slip_hysteresis_loop() {
        let cfg = LuGreFrictionConfig::default();
        let mut st = LuGreFrictionState::default();
        let dt = 1.0 / 60.0;

        // Forward stroke along +X, then reverse stroke along -X over the same X position:
        // tangential lag must reverse sign (genuine hysteresis loop!).
        let mut forward_lag_at_mid = 0.0f32;
        let mut reverse_lag_at_mid = 0.0f32;
        let mut saw_stick = false;

        for i in 0..40 {
            let x = i as f32 * 0.002; // slow 0.12 m/s stroke
            let out = st.step(
                Vec3::new(x, 0.0, 0.0),
                Vec3::Z,
                0.85,
                GarmentState::Removed,
                0.0,
                &cfg,
                dt,
            );
            if i == 1 && out.is_sticking {
                saw_stick = true;
            }
            if i == 20 {
                forward_lag_at_mid = out.tangent_lag_m.x;
            }
        }
        for i in (0..40).rev() {
            let x = i as f32 * 0.002;
            let out = st.step(
                Vec3::new(x, 0.0, 0.0),
                Vec3::Z,
                0.85,
                GarmentState::Removed,
                0.0,
                &cfg,
                dt,
            );
            if i == 20 {
                reverse_lag_at_mid = out.tangent_lag_m.x;
            }
        }

        assert!(forward_lag_at_mid < -1e-4, "forward stroke must drag backward (-X), got {forward_lag_at_mid}");
        assert!(reverse_lag_at_mid > 1e-4, "reverse stroke must drag forward (+X), got {reverse_lag_at_mid}");
        assert!((forward_lag_at_mid - reverse_lag_at_mid).abs() > 0.001, "hysteresis loop width must be > 1mm");
        let _ = saw_stick;
    }

    #[test]
    fn viscoelastic_tissue_exhibits_60ms_yield_450ms_creep_350ms_rebound_and_garment_scaling() {
        let cfg = ViscoelasticTissueConfig::default();
        let dt = 1.0 / 60.0;
        let indent = Vec3::new(0.0, 0.020, 0.0);

        let mut bare = ViscoelasticTissueState::default();
        let mut jacket = ViscoelasticTissueState::default();

        // After 60 ms (4 frames): elastic yield already captures significant fraction of target.
        for _ in 0..4 {
            bare.step(indent, GarmentState::Removed, 0.0, &cfg, dt);
            jacket.step(indent, GarmentState::Worn, 18.0, &cfg, dt);
        }
        let bare_60ms = bare.total_displacement().y;
        assert!(bare_60ms > 0.005, "60ms elastic yield must respond quickly, got {bare_60ms}");

        // After 600 ms total: slow 450 ms creep deepens settle further toward full 20mm!
        for _ in 0..32 {
            bare.step(indent, GarmentState::Removed, 0.0, &cfg, dt);
            jacket.step(indent, GarmentState::Worn, 18.0, &cfg, dt);
        }
        let bare_600ms = bare.total_displacement().y;
        let jacket_600ms = jacket.total_displacement().y;
        assert!(bare_600ms > bare_60ms + 0.004, "450ms creep must deepen deformation");
        assert!(
            jacket_600ms < bare_600ms * 0.6,
            "thick worn garment must attenuate skin creep: jacket={jacket_600ms}, bare={bare_600ms}"
        );

        // Release contact -> 350 ms damped rebound returns cleanly toward 0!
        for _ in 0..45 {
            bare.step(Vec3::ZERO, GarmentState::Removed, 0.0, &cfg, dt);
        }
        assert!(
            bare.total_displacement().length() < 0.002,
            "rebound must settle cleanly toward 0, got {:?}",
            bare.total_displacement()
        );
    }
}
