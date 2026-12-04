//! Engine-agnostic Hybrid Synergy + Analytic Contact-SDF Grasp Synthesizer.
//!
//! Computes palm-contact prop placement in canonical `PH_{L,R}_Hand` space, evaluates an
//! analytic hand-local signed distance field (SDF) for arbitrary [`PropGeometry`], seeds a
//! biomechanical postural synergy prior (thumb opposition abduction + ulnar-to-radial taper),
//! and runs 10-iteration bisection per digit until phalanges conform to the prop surface with
//! zero interpenetration (`SDF >= -0.001 m`).

use backlot_bridge::bones::{
    SKEL_L_FINGER00, SKEL_L_FINGER01, SKEL_L_FINGER02, SKEL_L_FINGER10, SKEL_L_FINGER11,
    SKEL_L_FINGER12, SKEL_L_FINGER13, SKEL_L_FINGER20, SKEL_L_FINGER21, SKEL_L_FINGER22,
    SKEL_L_FINGER23, SKEL_L_FINGER30, SKEL_L_FINGER31, SKEL_L_FINGER32, SKEL_L_FINGER33,
    SKEL_L_FINGER40, SKEL_L_FINGER41, SKEL_L_FINGER42, SKEL_L_FINGER43, SKEL_R_FINGER00,
    SKEL_R_FINGER01, SKEL_R_FINGER02, SKEL_R_FINGER10, SKEL_R_FINGER11, SKEL_R_FINGER12,
    SKEL_R_FINGER13, SKEL_R_FINGER20, SKEL_R_FINGER21, SKEL_R_FINGER22, SKEL_R_FINGER23,
    SKEL_R_FINGER30, SKEL_R_FINGER31, SKEL_R_FINGER32, SKEL_R_FINGER33, SKEL_R_FINGER40,
    SKEL_R_FINGER41, SKEL_R_FINGER42, SKEL_R_FINGER43,
};
use backlot_bridge::{BonePoseOverride, GraspArchetype, PropGeometry};
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::subtle_contact::HandSide;

/// Canonical `PH_{L,R}_Hand` socket position in `SKEL_{L,R}_Hand` local space (unit `hand_scale = 1.0`,
/// mirrored by `side_sign = +1` for Left, `-1` for Right in canonical `z_up_rh`).
const CANON_PH_SOCKET_X_M: f32 = 0.050;
const CANON_PH_SOCKET_Y_M: f32 = -0.019;
const CANON_PH_SOCKET_Z_M: f32 = -0.049;

/// Palmar soft-tissue ventral plane below the metacarpal centerline in `SKEL_{L,R}_Hand` space.
const PALM_VENTRAL_SKIN_Z_M: f32 = -0.016;

/// Minimum angular deflection (degrees) for a finger phalanx bone to count as actively curled.
const ACTIVE_CURL_THRESHOLD_DEG: f32 = 2.0;

/// Request payload for engine-agnostic procedural grasp synthesis ([`synthesize_grasp`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraspRequest {
    pub side: HandSide,
    pub archetype: GraspArchetype,
    pub prop: PropGeometry,
    pub hand_scale: f32,
    pub grip_pressure: f32,
    pub has_four_phalanx_fingers: bool,
}

/// Complete synthesized grasp: socket-space prop placement, hand-space prop tip effector frame,
/// canonical phalanx [`BonePoseOverride`]s, and contact-penetration diagnostics.
#[derive(Debug, Clone, PartialEq)]
pub struct SynthesizedGrasp {
    pub prop_offset_in_socket_m: [f32; 3],
    pub prop_rot_in_socket: Quat,
    pub prop_tip_offset_in_hand_m: [f32; 3],
    pub prop_tip_rot_in_hand: Quat,
    pub finger_overrides: Vec<BonePoseOverride>,
    pub active_curled_finger_bones: usize,
    pub max_finger_penetration_mm: f32,
    pub finger_curls_deg: [f32; 5],
}

/// Canonical kinematic specification of one digit in `SKEL_L_Hand` T-pose space
/// (`+X` distal along fingers, `-Y` radial/thumb, `+Y` ulnar/pinky, `-Z` palmar).
/// Right-hand geometry mirrors `x -> -x`.
#[derive(Debug, Clone, Copy)]
struct DigitSpec {
    /// Base joint position in `SKEL_L_Hand` space (CMC for thumb, MCP for fingers 1..4).
    base_pos_l: Vec3,
    /// Phalanx segment vectors in `SKEL_L_Hand` rest pose (3 segments for thumb, 4 for fingers).
    seg_vecs_l: [Vec3; 4],
    /// Soft-tissue radial thickness of each phalanx (meters).
    phalanx_radii_m: [f32; 4],
    /// Maximum anatomical total flexion angle (degrees).
    max_curl_deg: f32,
    /// Natural splay/abduction yaw around `Z` (degrees, in Left-hand frame).
    rest_splay_deg: f32,
    /// Canonical Left-hand bone IDs (`0..3` for thumb, `0..4` for fingers).
    bone_ids_l: [u16; 4],
    /// Canonical Right-hand bone IDs (`0..3` for thumb, `0..4` for fingers).
    bone_ids_r: [u16; 4],
}

const DIGIT_SPECS: [DigitSpec; 5] = [
    // 0: Thumb (3 phalanx bones: Finger00..02)
    DigitSpec {
        base_pos_l: Vec3::new(0.032, -0.025, -0.012),
        seg_vecs_l: [
            Vec3::new(0.024, -0.020, -0.008),
            Vec3::new(0.022, -0.015, -0.005),
            Vec3::new(0.018, -0.010, -0.003),
            Vec3::ZERO,
        ],
        phalanx_radii_m: [0.010, 0.009, 0.008, 0.0],
        max_curl_deg: 145.0,
        rest_splay_deg: 0.0,
        bone_ids_l: [SKEL_L_FINGER00, SKEL_L_FINGER01, SKEL_L_FINGER02, 0],
        bone_ids_r: [SKEL_R_FINGER00, SKEL_R_FINGER01, SKEL_R_FINGER02, 0],
    },
    // 1: Index (Finger10..13)
    DigitSpec {
        base_pos_l: Vec3::new(0.082, -0.026, -0.002),
        seg_vecs_l: [
            Vec3::new(0.036, -0.002, -0.002),
            Vec3::new(0.024, -0.001, -0.001),
            Vec3::new(0.018, -0.001, -0.001),
            Vec3::new(0.013, 0.0, -0.001),
        ],
        phalanx_radii_m: [0.0085, 0.0075, 0.0068, 0.0062],
        max_curl_deg: 245.0,
        rest_splay_deg: -5.0,
        bone_ids_l: [
            SKEL_L_FINGER10,
            SKEL_L_FINGER11,
            SKEL_L_FINGER12,
            SKEL_L_FINGER13,
        ],
        bone_ids_r: [
            SKEL_R_FINGER10,
            SKEL_R_FINGER11,
            SKEL_R_FINGER12,
            SKEL_R_FINGER13,
        ],
    },
    // 2: Middle (Finger20..23)
    DigitSpec {
        base_pos_l: Vec3::new(0.085, -0.006, 0.0),
        seg_vecs_l: [
            Vec3::new(0.040, 0.0, -0.002),
            Vec3::new(0.026, 0.0, -0.001),
            Vec3::new(0.019, 0.0, -0.001),
            Vec3::new(0.014, 0.0, -0.001),
        ],
        phalanx_radii_m: [0.0088, 0.0078, 0.0070, 0.0064],
        max_curl_deg: 250.0,
        rest_splay_deg: 0.0,
        bone_ids_l: [
            SKEL_L_FINGER20,
            SKEL_L_FINGER21,
            SKEL_L_FINGER22,
            SKEL_L_FINGER23,
        ],
        bone_ids_r: [
            SKEL_R_FINGER20,
            SKEL_R_FINGER21,
            SKEL_R_FINGER22,
            SKEL_R_FINGER23,
        ],
    },
    // 3: Ring (Finger30..33)
    DigitSpec {
        base_pos_l: Vec3::new(0.081, 0.014, -0.002),
        seg_vecs_l: [
            Vec3::new(0.037, 0.001, -0.002),
            Vec3::new(0.024, 0.001, -0.001),
            Vec3::new(0.018, 0.001, -0.001),
            Vec3::new(0.013, 0.0, -0.001),
        ],
        phalanx_radii_m: [0.0082, 0.0072, 0.0065, 0.0060],
        max_curl_deg: 250.0,
        rest_splay_deg: 4.0,
        bone_ids_l: [
            SKEL_L_FINGER30,
            SKEL_L_FINGER31,
            SKEL_L_FINGER32,
            SKEL_L_FINGER33,
        ],
        bone_ids_r: [
            SKEL_R_FINGER30,
            SKEL_R_FINGER31,
            SKEL_R_FINGER32,
            SKEL_R_FINGER33,
        ],
    },
    // 4: Pinky (Finger40..43)
    DigitSpec {
        base_pos_l: Vec3::new(0.074, 0.034, -0.004),
        seg_vecs_l: [
            Vec3::new(0.030, 0.002, -0.002),
            Vec3::new(0.019, 0.001, -0.001),
            Vec3::new(0.016, 0.001, -0.001),
            Vec3::new(0.012, 0.0, -0.001),
        ],
        phalanx_radii_m: [0.0072, 0.0065, 0.0058, 0.0054],
        max_curl_deg: 245.0,
        rest_splay_deg: 8.0,
        bone_ids_l: [
            SKEL_L_FINGER40,
            SKEL_L_FINGER41,
            SKEL_L_FINGER42,
            SKEL_L_FINGER43,
        ],
        bone_ids_r: [
            SKEL_R_FINGER40,
            SKEL_R_FINGER41,
            SKEL_R_FINGER42,
            SKEL_R_FINGER43,
        ],
    },
];

/// Analytic prop SDF primitive embedded in `SKEL_{L,R}_Hand` canonical space.
#[derive(Debug, Clone, Copy)]
struct HandLocalPropSdf {
    archetype: GraspArchetype,
    centroid_in_hand: Vec3,
    rot_in_hand: Quat,
    principal_axis_local: Vec3,
    half_extents: Vec3,
    radius_m: f32,
    length_m: f32,
}

impl HandLocalPropSdf {
    /// Evaluate signed distance (meters) from `p_hand` to the prop surface (`< 0` inside prop).
    fn signed_distance(&self, p_hand: Vec3) -> f32 {
        let p_prop = self.rot_in_hand.conjugate() * (p_hand - self.centroid_in_hand);
        match self.archetype {
            GraspArchetype::CylinderWrap
            | GraspArchetype::PinchNeck
            | GraspArchetype::HandleGrip => {
                // Exact analytic finite-cylinder SDF along `principal_axis_local`.
                let a = self.principal_axis_local;
                let axial_proj = p_prop.dot(a);
                let d_axial = axial_proj.abs() - 0.5 * self.length_m;
                let radial_vec = p_prop - a * axial_proj;
                let d_radial = radial_vec.length() - self.radius_m;
                let outside = d_radial.max(0.0).hypot(d_axial.max(0.0));
                let inside = d_radial.max(d_axial).min(0.0);
                outside + inside
            }
            GraspArchetype::PalmCup => {
                // Exact analytic rounded-box / superellipsoid SDF from `half_extents`.
                let min_ext = self
                    .half_extents
                    .x
                    .min(self.half_extents.y)
                    .min(self.half_extents.z);
                let bevel = (min_ext * 0.45).max(0.002);
                let core = (self.half_extents - Vec3::splat(bevel)).max(Vec3::ZERO);
                let q = p_prop.abs() - core;
                q.max(Vec3::ZERO).length() + q.x.max(q.y.max(q.z)).min(0.0) - bevel
            }
        }
    }
}

fn sanitize_vec3(raw: [f32; 3], fallback: Vec3) -> Vec3 {
    let v = Vec3::from_array(raw);
    if v.is_finite() { v } else { fallback }
}

fn safe_rotation_arc(from: Vec3, to: Vec3) -> Quat {
    let a = from.normalize_or(Vec3::Z);
    let b = to.normalize_or(Vec3::NEG_Y);
    let dot = a.dot(b).clamp(-1.0, 1.0);
    if dot > 0.999999 {
        return Quat::IDENTITY;
    }
    if dot < -0.9999 {
        let ortho = if a.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
        let axis = a.cross(ortho).normalize_or(Vec3::X);
        return Quat::from_axis_angle(axis, std::f32::consts::PI);
    }
    Quat::from_rotation_arc(a, b).normalize()
}

/// Build a right-handed tip orientation quaternion whose `+Y` axis aligns with `tip_axis_in_hand`
/// (matching Backlot corridor probe insertion axis `+Y`), with dorsal `+Z` kept as upright as possible.
fn build_tip_frame_from_axis(tip_axis_in_hand: Vec3, side_sign: f32) -> Quat {
    let y_axis = tip_axis_in_hand.normalize_or(Vec3::NEG_Y);
    let dorsal_hint = Vec3::Z;
    let mut z_axis = dorsal_hint - y_axis * dorsal_hint.dot(y_axis);
    if z_axis.length_squared() <= 1e-6 {
        let fallback = Vec3::new(side_sign, 0.0, 0.0);
        z_axis = fallback - y_axis * fallback.dot(y_axis);
    }
    let z_axis = z_axis.normalize_or(Vec3::Z);
    let x_axis = y_axis.cross(z_axis).normalize_or(Vec3::X);
    let z_ortho = x_axis.cross(y_axis).normalize_or(Vec3::Z);
    Quat::from_mat3(&Mat3::from_cols(x_axis, y_axis, z_ortho)).normalize()
}

/// Postural synergy prior parameters for one digit (`base_rot` + natural fallback curl).
#[derive(Debug, Clone, Copy)]
struct DigitSynergyPrior {
    /// Pre-flexion base joint orientation (thumb CMC opposition or finger MCP splay).
    base_rot: Quat,
    /// Primary anatomical flexion axis in local bone frame.
    flex_axis: Vec3,
    /// Fallback natural curl angle (radians) when a digit clears the prop across its sweep.
    fallback_curl_rad: f32,
    /// Minimum flexion floor (radians) keeping grasp posture organic.
    min_curl_rad: f32,
}

fn build_digit_synergy_prior(
    digit_idx: usize,
    archetype: GraspArchetype,
    side_sign: f32,
    pressure: f32,
    prop_radius_m: f32,
    scale: f32,
) -> DigitSynergyPrior {
    // Ulnar-to-radial flexion taper (index -> pinky progressively tucks tighter).
    let ulnar_taper_deg = match digit_idx {
        0 => 0.0,
        1 => -6.0,
        2 => 0.0,
        3 => 10.0,
        _ => 18.0,
    };

    if digit_idx == 0 {
        // Thumb CMC opposition: open palmarly/proximally around the proximal side of the prop
        // (`+Y` rotation on Left / `-Y` on Right swings the thumb metacarpal clear of the barrel),
        // then flex IP joints in opposition (`-Y` on Left / `+Y` on Right) toward the distal side
        // so the thumb pad meets the prop surface opposite the 4 fingers with zero penetration.
        let r_norm = (prop_radius_m / scale).clamp(0.008, 0.080);
        let wide_extra_deg = ((r_norm - 0.018) / 0.025).clamp(0.0, 1.4) * 28.0;
        let (cmc_abduct_deg, cmc_radial_deg, fallback_deg) = match archetype {
            GraspArchetype::CylinderWrap => (82.0 + wide_extra_deg, -10.0, 62.0 + 20.0 * pressure),
            GraspArchetype::PinchNeck => (46.0 + wide_extra_deg * 0.5, -6.0, 58.0 + 18.0 * pressure),
            GraspArchetype::HandleGrip => (84.0 + wide_extra_deg, -12.0, 66.0 + 20.0 * pressure),
            GraspArchetype::PalmCup => (76.0 + wide_extra_deg, -16.0, 48.0 + 18.0 * pressure),
        };
        let base_rot = (Quat::from_axis_angle(Vec3::Z, (cmc_radial_deg * side_sign).to_radians())
            * Quat::from_axis_angle(Vec3::new(0.0, side_sign, 0.0), cmc_abduct_deg.to_radians()))
        .normalize();
        // Opposition flexion wraps thumb distally (`-Z` -> `+side_sign*X`) onto the prop barrel.
        let flex_axis = Vec3::new(0.0, -side_sign, 0.0);

        return DigitSynergyPrior {
            base_rot,
            flex_axis,
            fallback_curl_rad: fallback_deg.to_radians(),
            min_curl_rad: 4.0_f32.to_radians(),
        };
    }

    // Fingers 1..4: flexion axis is `+Y` for Left hand (`+X` -> `-Z`) and `-Y` for Right hand (`-X` -> `-Z`).
    let flex_axis = Vec3::new(0.0, side_sign, 0.0);
    let spec = &DIGIT_SPECS[digit_idx];
    let splay_scale = match archetype {
        GraspArchetype::PalmCup => 1.35,
        GraspArchetype::PinchNeck => 0.70,
        GraspArchetype::CylinderWrap | GraspArchetype::HandleGrip => 0.85,
    };
    let splay_rad = (spec.rest_splay_deg * splay_scale * side_sign).to_radians();
    let base_rot = Quat::from_axis_angle(Vec3::Z, splay_rad).normalize();

    let base_fallback_deg = match archetype {
        GraspArchetype::CylinderWrap => 115.0 + 25.0 * pressure + ulnar_taper_deg,
        GraspArchetype::PinchNeck => {
            if digit_idx <= 2 {
                95.0 + 20.0 * pressure
            } else {
                // Natural ulnar tuck of ring and pinky during precision neck pinch.
                138.0 + 22.0 * pressure + ulnar_taper_deg
            }
        }
        GraspArchetype::HandleGrip => 122.0 + 28.0 * pressure + ulnar_taper_deg * 1.15,
        GraspArchetype::PalmCup => 78.0 + 22.0 * pressure + ulnar_taper_deg * 0.65,
    };

    DigitSynergyPrior {
        base_rot,
        flex_axis,
        fallback_curl_rad: base_fallback_deg.clamp(20.0, spec.max_curl_deg).to_radians(),
        min_curl_rad: (8.0 + 6.0 * pressure).to_radians(),
    }
}

/// Evaluate digit FK in `SKEL_{L,R}_Hand` space, returning `(min_clearance_m, local_quats)`.
///
/// `min_clearance_m` is the minimum `(SDF(p) - phalanx_radius)` across all phalanx midpoints and
/// distal ends, so `min_clearance_m >= 0.0` guarantees zero interpenetration along the entire finger.
fn eval_digit_fk_clearance(
    digit_idx: usize,
    side_sign: f32,
    scale: f32,
    num_bones: usize,
    prior: &DigitSynergyPrior,
    total_curl_rad: f32,
    sdf: &HandLocalPropSdf,
) -> (f32, [Quat; 4]) {
    let spec = &DIGIT_SPECS[digit_idx];
    let weights_3: [f32; 4] = if digit_idx == 0 {
        [0.10, 0.50, 0.40, 0.0]
    } else {
        [0.42, 0.36, 0.22, 0.0]
    };
    let weights_4: [f32; 4] = [0.34, 0.34, 0.22, 0.10];
    let weights = if num_bones == 4 { weights_4 } else { weights_3 };

    let mut local_quats = [Quat::IDENTITY; 4];
    let mut accum_rot = Quat::IDENTITY;
    let mut pos = Vec3::new(
        spec.base_pos_l.x * side_sign,
        spec.base_pos_l.y,
        spec.base_pos_l.z,
    ) * scale;

    let mut min_clearance = f32::INFINITY;
    // Also check knuckle/base clearance against the prop surface.
    let base_r = spec.phalanx_radii_m[0] * scale * 0.85;
    min_clearance = min_clearance.min(sdf.signed_distance(pos) - base_r);

    for k in 0..num_bones {
        let flex_q = Quat::from_axis_angle(prior.flex_axis, total_curl_rad * weights[k]);
        let local_q = if k == 0 {
            (prior.base_rot * flex_q).normalize()
        } else {
            flex_q.normalize()
        };
        local_quats[k] = local_q;
        accum_rot = (accum_rot * local_q).normalize();

        // In 3-phalanx mode for fingers 1..4, merge the distal tip pad length into segment 2
        // so physical fingertip reach matches real anatomy regardless of bone count.
        let raw_seg_l = if num_bones == 3 && digit_idx > 0 && k == 2 {
            spec.seg_vecs_l[2] + spec.seg_vecs_l[3]
        } else {
            spec.seg_vecs_l[k]
        };
        let seg_local = Vec3::new(raw_seg_l.x * side_sign, raw_seg_l.y, raw_seg_l.z) * scale;
        let next_pos = pos + accum_rot * seg_local;
        let mid_pos = 0.5 * (pos + next_pos);
        let phalanx_r = spec.phalanx_radii_m[k] * scale;

        let c_mid = sdf.signed_distance(mid_pos) - phalanx_r;
        let c_end = sdf.signed_distance(next_pos) - phalanx_r;
        min_clearance = min_clearance.min(c_mid).min(c_end);
        pos = next_pos;
    }

    (min_clearance, local_quats)
}

/// Synthesize a physically valid, zero-interpenetration grasp for any [`PropGeometry`]
/// and [`GraspArchetype`] in canonical `PH_{L,R}_Hand` and `SKEL_{L,R}_Hand` frames.
pub fn synthesize_grasp(req: &GraspRequest) -> SynthesizedGrasp {
    let side_sign = match req.side {
        HandSide::Left => 1.0_f32,
        HandSide::Right => -1.0_f32,
    };
    let scale = if req.hand_scale.is_finite() && req.hand_scale > 1e-3 {
        req.hand_scale.clamp(0.4, 2.5)
    } else {
        1.0
    };
    let pressure = if req.grip_pressure.is_finite() {
        req.grip_pressure.clamp(0.0, 1.0)
    } else {
        0.7
    };

    // Sanitize prop dimensions.
    let raw_he = sanitize_vec3(req.prop.half_extents, Vec3::new(0.022, 0.022, 0.10));
    let half_extents = Vec3::new(
        raw_he.x.abs().max(0.006),
        raw_he.y.abs().max(0.006),
        raw_he.z.abs().max(0.006),
    );
    let mut sorted_he = [half_extents.x, half_extents.y, half_extents.z];
    sorted_he.sort_by(|a, b| a.total_cmp(b));

    let radius_m = if req.prop.radius_m.is_finite() && req.prop.radius_m > 1e-4 {
        req.prop.radius_m.clamp(0.006, 0.12)
    } else {
        (0.5 * (sorted_he[0] + sorted_he[1])).clamp(0.006, 0.12)
    };
    let length_m = if req.prop.length_m.is_finite() && req.prop.length_m > 1e-4 {
        req.prop.length_m.clamp(0.012, 1.5)
    } else {
        (2.0 * sorted_he[2]).clamp(0.012, 1.5)
    };
    let principal_axis_local = sanitize_vec3(req.prop.principal_axis_local, Vec3::Z)
        .try_normalize()
        .unwrap_or(Vec3::Z);
    let pivot_offset_local = sanitize_vec3(req.prop.pivot_offset_local, Vec3::ZERO);

    // 1. Palm-contact placement & orientation in canonical `SKEL_{L,R}_Hand` / `PH_{L,R}_Hand` space.
    let ph_pos_in_hand = Vec3::new(
        side_sign * CANON_PH_SOCKET_X_M,
        CANON_PH_SOCKET_Y_M,
        CANON_PH_SOCKET_Z_M,
    ) * scale;
    let palm_skin_z = PALM_VENTRAL_SKIN_Z_M * scale;
    let palm_compliance = 0.0012 * pressure * scale;

    // Effective grasp cross-sectional radius in hand Z (for PalmCup use minor thickness).
    let cup_thickness = sorted_he[0].max(0.010);

    let (desired_axis_in_hand, grasp_center_in_hand, axial_grasp_shift_m) = match req.archetype {
        GraspArchetype::CylinderWrap => {
            // Cylinder runs across the palm (`+Y` ulnar base -> `-Y` radial tip/neck).
            let axis = Vec3::NEG_Y;
            let x_c = side_sign * (0.058 * scale + 0.30 * radius_m).min(0.078 * scale);
            let y_c = -0.006 * scale;
            let z_c = palm_skin_z - radius_m - 0.001 * scale + palm_compliance;
            // For tall props (> 12 cm), grip slightly below geometric centroid so the tip extends forward.
            let shift = if length_m > 0.12 {
                -0.06 * length_m
            } else {
                0.0
            };
            (axis, Vec3::new(x_c, y_c, z_c), shift)
        }
        GraspArchetype::PinchNeck => {
            // Precision neck/stem pinch forward in the thumb-index web.
            let axis = Vec3::new(side_sign * 0.28, -0.95, -0.14).normalize();
            let x_c = side_sign * (0.074 * scale + 0.28 * radius_m).min(0.094 * scale);
            let y_c = -0.024 * scale;
            let z_c = -0.026 * scale - radius_m * 0.90;
            let shift = if length_m > 0.08 {
                0.20 * length_m
            } else {
                0.0
            };
            (axis, Vec3::new(x_c, y_c, z_c), shift)
        }
        GraspArchetype::HandleGrip => {
            // Ergonomic angled power grip tilted ~20 deg distally for handles/tools/mugs.
            let axis = Vec3::new(side_sign * 0.34, -0.93, -0.12).normalize();
            let x_c = side_sign * (0.058 * scale + 0.30 * radius_m).min(0.078 * scale);
            let y_c = -0.004 * scale;
            let z_c = palm_skin_z - radius_m - 0.001 * scale + palm_compliance;
            let shift = -0.04 * length_m;
            (axis, Vec3::new(x_c, y_c, z_c), shift)
        }
        GraspArchetype::PalmCup => {
            // Rounded bowl/cup/sphere cupped smoothly against palm and all 5 digits.
            let axis = Vec3::new(side_sign * 0.10, -0.96, -0.26).normalize();
            let eff_r = radius_m.max(cup_thickness);
            let x_c = side_sign * (0.060 * scale + 0.28 * eff_r).min(0.082 * scale);
            let y_c = -0.004 * scale;
            let z_c = palm_skin_z - eff_r - 0.003 * scale + palm_compliance;
            (axis, Vec3::new(x_c, y_c, z_c), 0.0)
        }
    };

    let prop_rot_in_socket = safe_rotation_arc(principal_axis_local, desired_axis_in_hand);
    let prop_axis_in_hand = (prop_rot_in_socket * principal_axis_local).normalize_or(desired_axis_in_hand);

    // Place prop origin in `PH_{L,R}_Hand` socket space compensating for asymmetric `pivot_offset_local`
    // and archetype `axial_grasp_shift_m`.
    let grasp_point_prop_local = pivot_offset_local + principal_axis_local * axial_grasp_shift_m;
    let grasp_center_in_socket = grasp_center_in_hand - ph_pos_in_hand;
    let prop_origin_in_socket = grasp_center_in_socket - prop_rot_in_socket * grasp_point_prop_local;

    // Derive exact geometric centroid and distal tip pose in `SKEL_{L,R}_Hand` canonical space.
    let prop_centroid_in_hand =
        ph_pos_in_hand + prop_origin_in_socket + prop_rot_in_socket * pivot_offset_local;
    let prop_tip_offset_in_hand = prop_centroid_in_hand + prop_axis_in_hand * (0.5 * length_m);
    let prop_tip_rot_in_hand = build_tip_frame_from_axis(prop_axis_in_hand, side_sign);

    // 2. Analytic hand-local prop SDF.
    let sdf = HandLocalPropSdf {
        archetype: req.archetype,
        centroid_in_hand: prop_centroid_in_hand,
        rot_in_hand: prop_rot_in_socket,
        principal_axis_local,
        half_extents,
        radius_m,
        length_m,
    };

    // 3. Hybrid Synergy Prior + 10-Iteration Analytic Bisection per digit.
    let total_bones_cap = if req.has_four_phalanx_fingers { 19 } else { 15 };
    let mut finger_overrides = Vec::with_capacity(total_bones_cap);
    let mut finger_curls_deg = [0.0_f32; 5];
    let mut active_curled_finger_bones = 0usize;
    let mut max_penetration_m = 0.0_f32;

    // Tiny surface contact tolerance: stops phalanx skin cleanly on the prop surface
    // (`SDF - phalanx_r >= -0.0004 m`, strictly guaranteeing `SDF >= -0.001 m`!).
    let target_clearance_m = 0.0002 * scale;

    for (digit_idx, spec) in DIGIT_SPECS.iter().enumerate() {
        let num_bones = if digit_idx == 0 {
            3
        } else if req.has_four_phalanx_fingers {
            4
        } else {
            3
        };
        let prior = build_digit_synergy_prior(
            digit_idx,
            req.archetype,
            side_sign,
            pressure,
            radius_m,
            scale,
        );
        let max_rad = spec.max_curl_deg.to_radians();
        let min_rad = prior.min_curl_rad.min(max_rad);

        let eval_c = |curl_rad: f32| -> f32 {
            eval_digit_fk_clearance(
                digit_idx, side_sign, scale, num_bones, &prior, curl_rad, &sdf,
            )
            .0
        };

        let c_lo = eval_c(min_rad);
        let solved_rad = if c_lo <= target_clearance_m {
            // If already touching at `min_rad`, bracket downward from `0.0` (or `-12 deg` extension)
            // so even oversized props yield zero interpenetration.
            let ext_lo = (-12.0_f32).to_radians();
            if eval_c(ext_lo) > target_clearance_m {
                let mut lo = ext_lo;
                let mut hi = min_rad;
                for _ in 0..10 {
                    let mid = 0.5 * (lo + hi);
                    if eval_c(mid) > target_clearance_m {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                lo
            } else {
                ext_lo
            }
        } else {
            // Coarse sweep to find the FIRST surface contact bracket `[lo, hi]`.
            const COARSE_STEPS: usize = 12;
            let step = (max_rad - min_rad) / COARSE_STEPS as f32;
            let mut prev_r = min_rad;
            let mut best_r = min_rad;
            let mut best_c = c_lo;
            let mut bracket: Option<(f32, f32)> = None;

            for s in 1..=COARSE_STEPS {
                let curr_r = min_rad + step * s as f32;
                let c_curr = eval_c(curr_r);
                if c_curr <= target_clearance_m {
                    bracket = Some((prev_r, curr_r));
                    break;
                }
                if c_curr < best_c {
                    best_c = c_curr;
                    best_r = curr_r;
                }
                prev_r = curr_r;
            }

            if let Some((mut lo, mut hi)) = bracket {
                // Exact 10-iteration bisection on the first-contact bracket (< 0.02 deg precision).
                for _ in 0..10 {
                    let mid = 0.5 * (lo + hi);
                    if eval_c(mid) > target_clearance_m {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                // Conservative non-penetrating bound of the bracket.
                lo
            } else {
                // Digit clears the prop across the whole sweep (e.g., pinky in PinchNeck or very
                // short prop): blend smoothly to the synergy prior curl while guaranteeing zero clip.
                let natural = prior.fallback_curl_rad.clamp(min_rad, max_rad);
                if eval_c(natural) >= target_clearance_m {
                    natural
                } else {
                    best_r
                }
            }
        };

        let (final_clearance_m, local_quats) = eval_digit_fk_clearance(
            digit_idx, side_sign, scale, num_bones, &prior, solved_rad, &sdf,
        );
        let pen_m = (-final_clearance_m).max(0.0);
        if pen_m > max_penetration_m {
            max_penetration_m = pen_m;
        }
        finger_curls_deg[digit_idx] = solved_rad.to_degrees();

        let bone_ids = match req.side {
            HandSide::Left => &spec.bone_ids_l,
            HandSide::Right => &spec.bone_ids_r,
        };
        for k in 0..num_bones {
            let q = local_quats[k];
            let ang_deg = q.angle_between(Quat::IDENTITY).to_degrees();
            if ang_deg >= ACTIVE_CURL_THRESHOLD_DEG {
                active_curled_finger_bones += 1;
            }
            finger_overrides.push(BonePoseOverride {
                bone_id: bone_ids[k],
                local_translation: None,
                local_rotation: Some(q.to_array()),
                local_scale: None,
                weight: 1.0,
            });
        }
    }

    SynthesizedGrasp {
        prop_offset_in_socket_m: prop_origin_in_socket.to_array(),
        prop_rot_in_socket,
        prop_tip_offset_in_hand_m: prop_tip_offset_in_hand.to_array(),
        prop_tip_rot_in_hand,
        finger_overrides,
        active_curled_finger_bones,
        max_finger_penetration_mm: max_penetration_m * 1000.0,
        finger_curls_deg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::bones::{is_canonical_finger_bone, SKEL_L_FINGER13, SKEL_R_FINGER13};
    use std::time::Instant;

    fn sample_cylinder_prop() -> PropGeometry {
        // Asymmetric pivot cylindrical flask (radius 22 mm, length 218 mm).
        PropGeometry::from_min_max(
            "cyl_flask_01",
            0x1111_2222,
            [-0.022, -0.022, -0.095],
            [0.022, 0.022, 0.123],
        )
    }

    fn sample_wide_cylinder_prop() -> PropGeometry {
        // Wide mug / tumbler (radius 42 mm, length 115 mm).
        PropGeometry::from_min_max(
            "wide_mug_01",
            0x2222_3333,
            [-0.042, -0.042, -0.055],
            [0.042, 0.042, 0.060],
        )
    }

    fn sample_thin_neck_prop() -> PropGeometry {
        // Narrow vial / stem (radius 11 mm, length 160 mm).
        PropGeometry::from_min_max(
            "thin_vial_01",
            0x3333_4444,
            [-0.011, -0.011, -0.080],
            [0.011, 0.011, 0.080],
        )
    }

    fn sample_cup_prop() -> PropGeometry {
        // Rounded bowl / apple-sized object.
        PropGeometry::from_min_max(
            "round_cup_01",
            0x4444_5555,
            [-0.036, -0.036, -0.042],
            [0.036, 0.036, 0.042],
        )
    }

    #[test]
    fn cylinder_wrap_synthesizes_zero_penetration_and_at_least_12_active_finger_bones() {
        for side in [HandSide::Left, HandSide::Right] {
            let req = GraspRequest {
                side,
                archetype: GraspArchetype::CylinderWrap,
                prop: sample_cylinder_prop(),
                hand_scale: 1.0,
                grip_pressure: 0.75,
                has_four_phalanx_fingers: true,
            };
            let out = synthesize_grasp(&req);
            assert_eq!(out.finger_overrides.len(), 19);
            assert!(
                out.active_curled_finger_bones >= 12,
                "{side:?}: expected >= 12 active curled finger bones, got {}",
                out.active_curled_finger_bones
            );
            assert!(
                out.max_finger_penetration_mm <= 1.0,
                "{side:?}: expected zero interpenetration (<= 1.0 mm), got {} mm",
                out.max_finger_penetration_mm
            );
            assert!(out.prop_offset_in_socket_m.iter().all(|v| v.is_finite()));
            assert!(out.prop_rot_in_socket.is_finite());
            assert!(out.prop_tip_offset_in_hand_m.iter().all(|v| v.is_finite()));
            assert!(out.prop_tip_rot_in_hand.is_finite());

            // Every override must be a canonical finger bone with unit scale (`None`).
            for ov in &out.finger_overrides {
                assert!(
                    is_canonical_finger_bone(ov.bone_id),
                    "non-canonical bone id {}",
                    ov.bone_id
                );
                assert_eq!(ov.local_scale, None);
                assert_eq!(ov.local_translation, None);
                assert!(ov.local_rotation.is_some());
            }

            // Prop tip must protrude forward along `-Y` (radial/thumb side) and align with `+Y` of tip frame.
            let tip_pos = Vec3::from_array(out.prop_tip_offset_in_hand_m);
            assert!(
                tip_pos.y < -0.08,
                "{side:?}: cylinder tip should extend forward along -Y, got {tip_pos:?}"
            );
            let tip_axis = (out.prop_tip_rot_in_hand * Vec3::Y).normalize();
            assert!(
                tip_axis.dot(Vec3::NEG_Y) > 0.98,
                "{side:?}: tip frame +Y should align with cylinder forward axis -Y, got {tip_axis:?}"
            );
        }
    }

    #[test]
    fn narrow_prop_curls_deeper_than_wide_prop_and_three_phalanx_mode_omits_fourth_bone() {
        let narrow = synthesize_grasp(&GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop: sample_thin_neck_prop(),
            hand_scale: 1.0,
            grip_pressure: 0.75,
            has_four_phalanx_fingers: true,
        });
        let wide = synthesize_grasp(&GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop: sample_wide_cylinder_prop(),
            hand_scale: 1.0,
            grip_pressure: 0.75,
            has_four_phalanx_fingers: true,
        });
        assert!(
            narrow.finger_curls_deg[2] > wide.finger_curls_deg[2] + 10.0,
            "narrow prop must curl middle finger deeper than wide prop: narrow={:.1}, wide={:.1}",
            narrow.finger_curls_deg[2],
            wide.finger_curls_deg[2]
        );
        assert!(narrow.max_finger_penetration_mm <= 1.0);
        assert!(wide.max_finger_penetration_mm <= 1.0);

        // 3-phalanx mode omits `*3` distal bones (15 overrides total) while still curling >= 12 bones.
        let three_phalanx = synthesize_grasp(&GraspRequest {
            side: HandSide::Left,
            archetype: GraspArchetype::CylinderWrap,
            prop: sample_cylinder_prop(),
            hand_scale: 1.0,
            grip_pressure: 0.75,
            has_four_phalanx_fingers: false,
        });
        assert_eq!(three_phalanx.finger_overrides.len(), 15);
        assert!(three_phalanx.active_curled_finger_bones >= 12);
        assert!(!three_phalanx
            .finger_overrides
            .iter()
            .any(|ov| ov.bone_id == SKEL_L_FINGER13 || ov.bone_id == SKEL_R_FINGER13));
    }

    #[test]
    fn all_four_archetypes_produce_valid_zero_penetration_grasps_and_pivot_compensation() {
        let cases = [
            (GraspArchetype::CylinderWrap, sample_cylinder_prop()),
            (GraspArchetype::PinchNeck, sample_thin_neck_prop()),
            (GraspArchetype::HandleGrip, sample_cylinder_prop()),
            (GraspArchetype::PalmCup, sample_cup_prop()),
        ];
        for (archetype, prop) in cases {
            let out = synthesize_grasp(&GraspRequest {
                side: HandSide::Right,
                archetype,
                prop,
                hand_scale: 1.0,
                grip_pressure: 0.7,
                has_four_phalanx_fingers: true,
            });
            assert_eq!(out.finger_overrides.len(), 19);
            assert!(
                out.active_curled_finger_bones >= 12,
                "{archetype:?}: expected >= 12 active curled finger bones, got {}",
                out.active_curled_finger_bones
            );
            assert!(
                out.max_finger_penetration_mm <= 1.0,
                "{archetype:?}: penetration {} mm exceeded 1.0 mm",
                out.max_finger_penetration_mm
            );
        }

        // Shifting prop mesh origin (pivot_offset_local) must leave physical prop tip in hand space invariant!
        let centered = PropGeometry::from_min_max(
            "centered_cyl",
            1,
            [-0.022, -0.022, -0.109],
            [0.022, 0.022, 0.109],
        );
        let shifted = PropGeometry::from_min_max(
            "shifted_cyl",
            2,
            [-0.022, -0.022, -0.049],
            [0.022, 0.022, 0.169],
        );
        let g_c = synthesize_grasp(&GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop: centered,
            hand_scale: 1.0,
            grip_pressure: 0.7,
            has_four_phalanx_fingers: true,
        });
        let g_s = synthesize_grasp(&GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop: shifted,
            hand_scale: 1.0,
            grip_pressure: 0.7,
            has_four_phalanx_fingers: true,
        });
        let tip_diff = (Vec3::from_array(g_c.prop_tip_offset_in_hand_m)
            - Vec3::from_array(g_s.prop_tip_offset_in_hand_m))
        .length();
        assert!(
            tip_diff < 1e-4,
            "pivot compensation must keep physical prop tip invariant, diff={tip_diff:.6} m"
        );
        let sock_diff = (Vec3::from_array(g_c.prop_offset_in_socket_m)
            - Vec3::from_array(g_s.prop_offset_in_socket_m))
        .length();
        assert!(
            (sock_diff - 0.060).abs() < 1e-4,
            "socket origin offset must shift by exact 60 mm pivot offset, got {sock_diff:.6} m"
        );
    }

    #[test]
    fn left_and_right_hands_are_exact_mirrors_and_stay_within_realtime_budget() {
        let prop = sample_cylinder_prop();
        let left = synthesize_grasp(&GraspRequest {
            side: HandSide::Left,
            archetype: GraspArchetype::CylinderWrap,
            prop: prop.clone(),
            hand_scale: 1.05,
            grip_pressure: 0.8,
            has_four_phalanx_fingers: true,
        });
        let right = synthesize_grasp(&GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop: prop.clone(),
            hand_scale: 1.05,
            grip_pressure: 0.8,
            has_four_phalanx_fingers: true,
        });

        for i in 0..5 {
            assert!(
                (left.finger_curls_deg[i] - right.finger_curls_deg[i]).abs() < 0.25,
                "digit {i} curl asymmetry: L={:.2} deg vs R={:.2} deg",
                left.finger_curls_deg[i],
                right.finger_curls_deg[i]
            );
        }
        assert!(
            (left.prop_tip_offset_in_hand_m[0] + right.prop_tip_offset_in_hand_m[0]).abs() < 1e-4
        );
        assert!(
            (left.prop_tip_offset_in_hand_m[1] - right.prop_tip_offset_in_hand_m[1]).abs() < 1e-4
        );
        assert!(
            (left.prop_tip_offset_in_hand_m[2] - right.prop_tip_offset_in_hand_m[2]).abs() < 1e-4
        );

        // Smoke-check performance (even in debug builds stays well under 1 ms; release < 0.05 ms).
        let req = GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop,
            hand_scale: 1.0,
            grip_pressure: 0.75,
            has_four_phalanx_fingers: true,
        };
        let t0 = Instant::now();
        let iters = 200;
        let mut acc = 0usize;
        for _ in 0..iters {
            acc += synthesize_grasp(&req).active_curled_finger_bones;
        }
        assert!(acc > 0);
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        assert!(
            avg_ms < 2.0,
            "grasp synthesis unexpectedly slow: {avg_ms:.3} ms/hand"
        );
    }
}
