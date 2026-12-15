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
use backlot_bridge::{
    hash_canonical_str, AttachedPropSnapshot, BonePoseOverride, GraspArchetype, PropGeometry,
};
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{manifest::SocketSpec, subtle_contact::HandSide};

/// Canonical `PH_{L,R}_Hand` socket position in `SKEL_{L,R}_Hand` local space (unit `hand_scale = 1.0`,
/// mirrored by `side_sign = +1` for Left, `-1` for Right in canonical `z_up_rh`).
const CANON_PH_SOCKET_X_M: f32 = 0.050;
const CANON_PH_SOCKET_Y_M: f32 = -0.019;
const CANON_PH_SOCKET_Z_M: f32 = -0.049;

/// Palmar soft-tissue ventral plane below the metacarpal centerline in `SKEL_{L,R}_Hand` space.
const PALM_VENTRAL_SKIN_Z_M: f32 = -0.016;

/// Minimum angular deflection (degrees) for a finger phalanx bone to count as actively curled.
const ACTIVE_CURL_THRESHOLD_DEG: f32 = 2.0;

/// Palm skin sample grid in `SKEL_L_Hand` space (`x` distal, `y` radial to ulnar), covering the
/// pad between the wrist crease and the knuckle line. The right hand mirrors `x`.
const PALM_SEAT_SAMPLE_X_M: [f32; 3] = [0.034, 0.054, 0.074];
const PALM_SEAT_SAMPLE_Y_M: [f32; 3] = [-0.022, 0.003, 0.028];

/// Deepest palm overlap the seat correction treats as a mis-sized prop. Beyond this the pose is
/// taken as meant to pass through the hand and is left alone.
const PALM_SEAT_MAX_SHIFT_M: f32 = 0.045;

/// Palmar abduction range (degrees) the thumb opposition search may reach.
const THUMB_ABDUCT_SEARCH_MIN_DEG: f32 = 12.0;
const THUMB_ABDUCT_SEARCH_MAX_DEG: f32 = 88.0;

/// Abduction offsets (degrees) tried, in order, when the thumb cannot reach the prop at its
/// archetype prior. Closing toward the fingers comes first because that is how a hand tightens a
/// grip; opening is the fallback for a prop that sits on the far side of the thumb.
const THUMB_OPPOSITION_SEARCH_BIAS_DEG: [f32; 19] = [
    -4.0, -8.0, -12.0, -16.0, -20.0, -24.0, -28.0, -32.0, -36.0, -40.0, -44.0, -48.0, -52.0, 4.0,
    8.0, 12.0, 16.0, 20.0, 24.0,
];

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
    /// Canonical prop bounding-box centroid relative to `PH_{L,R}_Hand` (for `AttachProp` on `PH_*`).
    pub prop_centroid_in_socket_m: [f32; 3],
    /// Canonical prop bounding-box centroid relative to `SKEL_{L,R}_Hand` (for `AttachProp` on `SKEL_*_Hand`).
    pub prop_centroid_in_hand_m: [f32; 3],
    /// Canonical prop rotation relative to `SKEL_{L,R}_Hand` (`ph_rot * prop_rot_in_socket`).
    pub prop_rot_in_hand: Quat,
    pub prop_tip_offset_in_hand_m: [f32; 3],
    pub prop_tip_rot_in_hand: Quat,
    pub finger_overrides: Vec<BonePoseOverride>,
    pub active_curled_finger_bones: usize,
    pub max_finger_penetration_mm: f32,
    pub finger_curls_deg: [f32; 5],
    /// How far an explicit prop pose was moved, in `SKEL_{L,R}_Hand` space, to bring the measured
    /// prop out of the palm. Zero when the pose was already clear or no explicit pose was given.
    /// Callers that attach the prop themselves add this to the pose they were given.
    pub palm_seat_shift_in_hand_m: [f32; 3],
    /// How far the solved hand reaches along the prop axis, measured by forward kinematics of the
    /// emitted digit pose, and how much of the prop is left free beyond it.
    pub hand_extent: HandAxialExtent,
}

/// Capacity of [`HandAxialExtent::surface_points_in_hand_m`]: 5 digits x up to 5 joint spheres
/// plus the palm pad samples.
pub const HAND_SURFACE_SAMPLE_CAP: usize = 32;

/// [`HandAxialExtent`] part tag for palm samples (digits are tagged `0` thumb .. `4` pinky).
pub const HAND_PART_PALM: u8 = 5;

/// Axial extent of a solved hand along the prop it holds.
///
/// Every hand surface sample is a sphere (joint centre plus the soft-tissue radius of the phalanx
/// that ends there, or a palm skin point) in `SKEL_{L,R}_Hand` space, taken from the same digit
/// forward kinematics the grasp solver uses, so it follows calibration and the solved curl.
/// Distances along the prop are measured from the prop's base (`0`) toward its tip
/// (`prop_length_m`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HandAxialExtent {
    pub prop_length_m: f32,
    /// Furthest any hand surface reaches toward the tip, from the base (m).
    pub tipward_reach_from_base_m: f32,
    /// Furthest any hand surface reaches toward the base, from the base (m). Negative when the
    /// hand overhangs the base.
    pub baseward_reach_from_base_m: f32,
    /// Prop length left free beyond the hand's leading edge: `prop_length_m - tipward_reach`.
    pub free_tip_length_m: f32,
    /// Axial span `[min, max]` (from base) of the four fingers' joint centres, where they wrap.
    pub finger_span_from_base_m: [f32; 2],
    /// Part whose surface leads toward the tip (`0` thumb .. `4` pinky, [`HAND_PART_PALM`]).
    pub leading_part: u8,
    /// Grip station (from base) the palm was seated at, when the solver placed the prop.
    pub grip_station_from_base_m: Option<f32>,
    /// `[x, y, z, radius]` hand-surface spheres in `SKEL_{L,R}_Hand` space.
    pub surface_points_in_hand_m: [[f32; 4]; HAND_SURFACE_SAMPLE_CAP],
    pub surface_parts: [u8; HAND_SURFACE_SAMPLE_CAP],
    pub surface_point_count: usize,
}

impl Default for HandAxialExtent {
    fn default() -> Self {
        Self {
            prop_length_m: 0.0,
            tipward_reach_from_base_m: 0.0,
            baseward_reach_from_base_m: 0.0,
            free_tip_length_m: 0.0,
            finger_span_from_base_m: [0.0; 2],
            leading_part: HAND_PART_PALM,
            grip_station_from_base_m: None,
            surface_points_in_hand_m: [[0.0; 4]; HAND_SURFACE_SAMPLE_CAP],
            surface_parts: [HAND_PART_PALM; HAND_SURFACE_SAMPLE_CAP],
            surface_point_count: 0,
        }
    }
}

impl HandAxialExtent {
    fn push_sample(&mut self, p: Vec3, radius_m: f32, part: u8) {
        if self.surface_point_count < HAND_SURFACE_SAMPLE_CAP && p.is_finite() {
            let i = self.surface_point_count;
            self.surface_points_in_hand_m[i] = [p.x, p.y, p.z, radius_m.max(0.0)];
            self.surface_parts[i] = part;
            self.surface_point_count += 1;
        }
    }

    /// Hand-surface spheres `(centre_in_hand, radius_m, part)`.
    pub fn samples(&self) -> impl Iterator<Item = (Vec3, f32, u8)> + '_ {
        self.surface_points_in_hand_m[..self.surface_point_count]
            .iter()
            .zip(self.surface_parts.iter())
            .map(|(s, &part)| (Vec3::new(s[0], s[1], s[2]), s[3], part))
    }

    /// Largest `(p . dir) + radius` over the hand surface, for a unit `dir_in_hand` in
    /// `SKEL_{L,R}_Hand` space (how far the hand reaches along `dir`). `-inf` when empty.
    pub fn max_reach_along(&self, dir_in_hand: Vec3) -> f32 {
        self.samples()
            .map(|(p, r, _)| p.dot(dir_in_hand) + r)
            .fold(f32::NEG_INFINITY, f32::max)
    }

    /// Measure the hand's samples against a prop whose base sits at `base_in_hand` with unit
    /// `axis_in_hand` pointing to the tip.
    fn measure_along_prop(&mut self, base_in_hand: Vec3, axis_in_hand: Vec3, length_m: f32) {
        let mut tipward = f32::NEG_INFINITY;
        let mut baseward = f32::INFINITY;
        let mut finger_lo = f32::INFINITY;
        let mut finger_hi = f32::NEG_INFINITY;
        let mut leading = HAND_PART_PALM;
        for (p, r, part) in self.samples() {
            let s = (p - base_in_hand).dot(axis_in_hand);
            if s + r > tipward {
                tipward = s + r;
                leading = part;
            }
            baseward = baseward.min(s - r);
            if (1..=4).contains(&part) {
                finger_lo = finger_lo.min(s);
                finger_hi = finger_hi.max(s);
            }
        }
        if !tipward.is_finite() {
            tipward = 0.0;
            baseward = 0.0;
        }
        if !finger_lo.is_finite() {
            finger_lo = tipward;
            finger_hi = tipward;
        }
        self.prop_length_m = length_m;
        self.tipward_reach_from_base_m = tipward;
        self.baseward_reach_from_base_m = baseward;
        self.free_tip_length_m = length_m - tipward;
        self.finger_span_from_base_m = [finger_lo, finger_hi];
        self.leading_part = leading;
    }
}

/// Joint-centre spheres of one digit collected during forward kinematics.
#[derive(Debug, Clone, Copy, Default)]
struct DigitSurfaceSamples {
    points: [Vec3; 5],
    radii: [f32; 5],
    count: usize,
}

impl DigitSurfaceSamples {
    fn push(&mut self, p: Vec3, radius_m: f32) {
        if self.count < self.points.len() {
            self.points[self.count] = p;
            self.radii[self.count] = radius_m;
            self.count += 1;
        }
    }
}

pub use backlot_bridge::{CalibratedDigitRest, CalibratedHandGeometry};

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
        max_curl_deg: 95.0,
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
#[derive(Debug, Clone)]
struct HandLocalPropSdf {
    archetype: GraspArchetype,
    centroid_in_hand: Vec3,
    rot_in_hand: Quat,
    principal_axis_local: Vec3,
    half_extents: Vec3,
    radius_m: f32,
    length_m: f32,
    segment_radii_base_to_tip_m: Vec<f32>,
}

fn sanitize_station_radius_m(raw: f32, fallback_m: f32) -> f32 {
    if raw.is_finite() && raw > 1e-4 {
        raw.clamp(0.002, 0.25)
    } else {
        fallback_m
    }
}

/// Evaluate piecewise-linear prop radius `r(t)` along normalized `t in [0, 1]`
/// ordered base (`t = 0`) -> shoulder -> neck -> tip (`t = 1`).
fn sample_tapered_radius_base_to_tip(
    radii_base_to_tip: &[f32],
    t: f32,
    fallback_radius_m: f32,
) -> f32 {
    if radii_base_to_tip.is_empty() {
        return fallback_radius_m;
    }
    if radii_base_to_tip.len() == 1 {
        return sanitize_station_radius_m(radii_base_to_tip[0], fallback_radius_m);
    }
    let u = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.5 };
    let max_idx = (radii_base_to_tip.len() - 1) as f32;
    let idx_f = (u * max_idx).clamp(0.0, max_idx);
    let i0 = (idx_f.floor() as usize).min(radii_base_to_tip.len() - 1);
    let i1 = (i0 + 1).min(radii_base_to_tip.len() - 1);
    let frac = (idx_f - i0 as f32).clamp(0.0, 1.0);
    let r0 = sanitize_station_radius_m(radii_base_to_tip[i0], fallback_radius_m);
    let r1 = sanitize_station_radius_m(radii_base_to_tip[i1], fallback_radius_m);
    r0 + (r1 - r0) * frac
}

impl HandLocalPropSdf {
    /// Evaluate signed distance (meters) from `p_hand` to the prop surface (`< 0` inside prop).
    fn signed_distance(&self, p_hand: Vec3) -> f32 {
        let p_prop = self.rot_in_hand.conjugate() * (p_hand - self.centroid_in_hand);
        if !self.segment_radii_base_to_tip_m.is_empty()
            || matches!(
                self.archetype,
                GraspArchetype::CylinderWrap
                    | GraspArchetype::PinchNeck
                    | GraspArchetype::HandleGrip
            )
        {
            // Exact analytic finite-cylinder / tapered multi-station SDF along `principal_axis_local`.
            let a = self.principal_axis_local;
            let axial_proj = p_prop.dot(a);
            let t = ((axial_proj / self.length_m.max(1e-4)) + 0.5).clamp(0.0, 1.0);
            let r_t = sample_tapered_radius_base_to_tip(
                &self.segment_radii_base_to_tip_m,
                t,
                self.radius_m,
            );
            let d_axial = axial_proj.abs() - 0.5 * self.length_m;
            let radial_vec = p_prop - a * axial_proj;
            let d_radial = radial_vec.length() - r_t;
            let outside = d_radial.max(0.0).hypot(d_axial.max(0.0));
            let inside = d_radial.max(d_axial).min(0.0);
            outside + inside
        } else {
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

/// Resolve a [`DigitSpec`] by optionally overriding `base_pos_l`, `seg_vecs_l`, and
/// `rest_splay_deg` from [`CalibratedHandGeometry`].
fn resolve_digit_spec(digit_idx: usize, calibrated: Option<&CalibratedHandGeometry>) -> DigitSpec {
    let base = DIGIT_SPECS[digit_idx];
    let Some(cal) = calibrated else {
        return base;
    };
    let c_digit = &cal.digits[digit_idx];
    let base_pos_l = sanitize_vec3(c_digit.base_pos_l, base.base_pos_l);
    let mut seg_vecs_l = base.seg_vecs_l;
    for i in 0..4 {
        seg_vecs_l[i] = sanitize_vec3(c_digit.seg_vecs_l[i], base.seg_vecs_l[i]);
    }
    let rest_splay_deg = if c_digit.rest_splay_deg.is_finite() {
        c_digit.rest_splay_deg.clamp(-45.0, 45.0)
    } else {
        base.rest_splay_deg
    };
    DigitSpec {
        base_pos_l,
        seg_vecs_l,
        rest_splay_deg,
        ..base
    }
}

/// Sanitized scalar and prop-dimension parameters shared across palm placement and grasp synthesis.
struct SanitizedGraspParams {
    side_sign: f32,
    scale: f32,
    pressure: f32,
    half_extents: Vec3,
    cup_thickness: f32,
    radius_m: f32,
    length_m: f32,
    principal_axis_local: Vec3,
    pivot_offset_local: Vec3,
}

fn sanitize_grasp_params(req: &GraspRequest) -> SanitizedGraspParams {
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

    SanitizedGraspParams {
        side_sign,
        scale,
        pressure,
        half_extents,
        cup_thickness: sorted_he[0].max(0.010),
        radius_m,
        length_m,
        principal_axis_local,
        pivot_offset_local,
    }
}

pub(crate) fn resolve_ph_pos_in_hand(
    side_sign: f32,
    scale: f32,
    calibrated: Option<&CalibratedHandGeometry>,
) -> Vec3 {
    let default_ph = Vec3::new(
        side_sign * CANON_PH_SOCKET_X_M,
        CANON_PH_SOCKET_Y_M,
        CANON_PH_SOCKET_Z_M,
    );
    calibrated
        .and_then(|c| c.ph_socket_local_m)
        .map(|raw| sanitize_vec3(raw, default_ph))
        .unwrap_or(default_ph)
        * scale
}

pub(crate) fn resolve_ph_rot_in_hand(calibrated: Option<&CalibratedHandGeometry>) -> Quat {
    calibrated
        .and_then(|c| c.ph_socket_rot_in_hand)
        .and_then(|raw| {
            let q = Quat::from_xyzw(raw[0], raw[1], raw[2], raw[3]);
            (q.is_finite() && q.length_squared() > 1e-8).then(|| q.normalize())
        })
        .unwrap_or(Quat::IDENTITY)
}

fn archetype_axis_and_shift(
    archetype: GraspArchetype,
    side_sign: f32,
    length_m: f32,
) -> (Vec3, f32) {
    match archetype {
        GraspArchetype::CylinderWrap => {
            let shift = if length_m > 0.12 {
                -0.06 * length_m
            } else {
                0.0
            };
            (Vec3::NEG_Y, shift)
        }
        GraspArchetype::PinchNeck => {
            let shift = if length_m > 0.08 {
                0.20 * length_m
            } else {
                0.0
            };
            (Vec3::new(side_sign * 0.28, -0.95, -0.14).normalize(), shift)
        }
        GraspArchetype::HandleGrip => (
            Vec3::new(side_sign * 0.34, -0.93, -0.12).normalize(),
            -0.04 * length_m,
        ),
        GraspArchetype::PalmCup => (
            Vec3::new(side_sign * 0.10, -0.96, -0.26).normalize(),
            0.0,
        ),
    }
}

fn grip_station_radius_m(
    params: &SanitizedGraspParams,
    archetype: GraspArchetype,
    axial_grasp_shift_m: f32,
    segment_radii_base_to_tip_m: &[f32],
) -> f32 {
    if segment_radii_base_to_tip_m.is_empty() {
        return params.radius_m;
    }
    let t_grip = (0.5 + axial_grasp_shift_m / params.length_m.max(1e-4)).clamp(0.0, 1.0);
    let r = sample_tapered_radius_base_to_tip(segment_radii_base_to_tip_m, t_grip, params.radius_m);
    if archetype == GraspArchetype::PalmCup {
        r.max(params.cup_thickness)
    } else {
        r
    }
}

#[allow(clippy::too_many_arguments)]
fn build_digit_synergy_prior(
    digit_idx: usize,
    spec: &DigitSpec,
    archetype: GraspArchetype,
    side_sign: f32,
    pressure: f32,
    prop_radius_m: f32,
    scale: f32,
    thumb_abduct_bias_deg: f32,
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
        // Anatomically grounded thumb CMC opposition: moderate palmar abduction (52..69 deg,
        // down from 82..110 deg) plus pronation around +X turns the thumb pad smoothly into
        // opposition against fingers 1..4 without penetrating wide or narrow props.
        let r_norm = (prop_radius_m / scale).clamp(0.008, 0.080);
        let wide_extra_deg = ((r_norm - 0.018) / 0.025).clamp(0.0, 1.4) * 18.0;
        let (cmc_abduct_deg, cmc_radial_deg, cmc_pronate_deg, fallback_deg): (f32, f32, f32, f32) =
            match archetype {
            GraspArchetype::CylinderWrap => {
                ((52.0 + wide_extra_deg).min(76.0), -14.0, 28.0, 48.0 + 18.0 * pressure)
            }
            GraspArchetype::PinchNeck => {
                ((38.0 + wide_extra_deg * 0.5).min(56.0), -10.0, 24.0, 44.0 + 16.0 * pressure)
            }
            GraspArchetype::HandleGrip => {
                ((52.0 + wide_extra_deg).min(76.0), -14.0, 28.0, 50.0 + 18.0 * pressure)
            }
            GraspArchetype::PalmCup => {
                ((50.0 + wide_extra_deg).min(76.0), -18.0, 24.0, 40.0 + 16.0 * pressure)
            }
        };
        // Under `x -> -x` mirror, pseudovector rotation around `+X` keeps the SAME sign while
        // `+Y` and `+Z` flip signs.
        // `thumb_abduct_bias_deg` is the opposition search offset: negative closes the thumb
        // toward the fingers, positive opens it away from the palm. Zero keeps the archetype prior.
        let cmc_abduct_deg = if thumb_abduct_bias_deg.is_finite() && thumb_abduct_bias_deg != 0.0 {
            (cmc_abduct_deg + thumb_abduct_bias_deg)
                .clamp(THUMB_ABDUCT_SEARCH_MIN_DEG, THUMB_ABDUCT_SEARCH_MAX_DEG)
        } else {
            cmc_abduct_deg
        };
        let base_rot = (Quat::from_axis_angle(Vec3::Z, (cmc_radial_deg * side_sign).to_radians())
            * Quat::from_axis_angle(Vec3::new(0.0, side_sign, 0.0), cmc_abduct_deg.to_radians())
            * Quat::from_axis_angle(Vec3::X, cmc_pronate_deg.to_radians()))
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

/// Per-joint flexion distribution weights for a digit given its bone count.
fn digit_curl_weights(digit_idx: usize, num_bones: usize) -> [f32; 4] {
    if digit_idx == 0 {
        [0.15, 0.45, 0.40, 0.0]
    } else if num_bones == 4 {
        // `Finger*0` is the anatomical palm metacarpal; keep index/middle rigid (0.0) and apply
        // only subtle palmar arch flexion to ring (0.03) and pinky (0.06), concentrating wrap at
        // PIP (`*2`) and DIP (`*3`) while MCP (`*1`) stays clear over thick props.
        let meta_w = match digit_idx {
            1 | 2 => 0.0,
            3 => 0.03,
            _ => 0.06,
        };
        let rem = 1.0 - meta_w;
        [meta_w, 0.32 * rem, 0.44 * rem, 0.24 * rem]
    } else {
        [0.34, 0.44, 0.22, 0.0]
    }
}

fn curl_rad_to_joint_angles(digit_idx: usize, num_bones: usize, total_curl_rad: f32) -> [f32; 4] {
    if total_curl_rad < 0.0 && digit_idx > 0 {
        let base_joint_idx = if num_bones == 4 { 1 } else { 0 };
        let mut ang = [0.0_f32; 4];
        ang[base_joint_idx] = total_curl_rad;
        return ang;
    }
    let weights = digit_curl_weights(digit_idx, num_bones);
    [
        total_curl_rad * weights[0],
        total_curl_rad * weights[1],
        total_curl_rad * weights[2],
        total_curl_rad * weights[3],
    ]
}

/// Evaluate digit FK in `SKEL_{L,R}_Hand` space for explicit per-joint flexion angles, returning
/// `(min_clearance_m, local_quats, seg_clearances_m)`.
///
/// `min_clearance_m` is the minimum `(SDF(p) - phalanx_radius)` across all evaluated phalanx
/// midpoints and distal ends; `seg_clearances_m[k]` is the minimum clearance of bone `k`'s
/// phalanx segment so distal joints can be progressively wrapped after a proximal phalanx stops.
#[allow(clippy::too_many_arguments)]
fn eval_digit_fk_angles(
    digit_idx: usize,
    spec: &DigitSpec,
    side_sign: f32,
    scale: f32,
    num_bones: usize,
    prior: &DigitSynergyPrior,
    joint_angles: &[f32; 4],
    sdf: &HandLocalPropSdf,
    skip_proximal_mid: bool,
    mut surface_out: Option<&mut DigitSurfaceSamples>,
) -> (f32, [Quat; 4], [f32; 4]) {
    let mut local_quats = [Quat::IDENTITY; 4];
    let mut seg_clearances = [f32::INFINITY; 4];
    let mut accum_rot = Quat::IDENTITY;
    let mut pos = Vec3::new(
        spec.base_pos_l.x * side_sign,
        spec.base_pos_l.y,
        spec.base_pos_l.z,
    ) * scale;
    if let Some(out) = surface_out.as_deref_mut() {
        // Thumb CMC / finger MCP knuckle carries the proximal phalanx's soft tissue.
        out.push(pos, spec.phalanx_radii_m[0] * scale);
    }

    let mut min_clearance = f32::INFINITY;
    // Check base clearance only for the movable thumb CMC (`digit_idx == 0`), not for fixed
    // finger MCP knuckles on the palm whose world position does not change with finger curl.
    if digit_idx == 0 {
        let base_r = spec.phalanx_radii_m[0] * scale * 0.85;
        let c_base = sdf.signed_distance(pos) - base_r;
        min_clearance = min_clearance.min(c_base);
        seg_clearances[0] = seg_clearances[0].min(c_base);
    }

    let base_joint_idx = if digit_idx > 0 && num_bones == 4 { 1 } else { 0 };
    for k in 0..num_bones {
        if digit_idx > 0 && num_bones == 4 && k == 0 {
            // Palm metacarpal (`Finger*0`): subtle palmar arch only, without MCP splay or
            // artificial phalanx advance (`spec.base_pos_l` is already the MCP knuckle).
            let local_q = if joint_angles[0].abs() > 1e-5 {
                Quat::from_axis_angle(prior.flex_axis, joint_angles[0]).normalize()
            } else {
                Quat::IDENTITY
            };
            local_quats[0] = local_q;
            accum_rot = (accum_rot * local_q).normalize();
            continue;
        }

        let flex_q = Quat::from_axis_angle(prior.flex_axis, joint_angles[k]);
        let local_q = if k == base_joint_idx {
            (prior.base_rot * flex_q).normalize()
        } else {
            flex_q.normalize()
        };
        local_quats[k] = local_q;
        accum_rot = (accum_rot * local_q).normalize();

        // Map `k` cleanly to proximal/middle/distal phalanx vectors and radii regardless of
        // whether the rig includes a metacarpal bone (`Finger*0` at `k == 0`).
        let (raw_seg_l, phalanx_r) = if digit_idx > 0 && num_bones == 4 {
            match k {
                1 => (spec.seg_vecs_l[0], spec.phalanx_radii_m[0] * scale),
                2 => (spec.seg_vecs_l[1], spec.phalanx_radii_m[1] * scale),
                _ => (
                    spec.seg_vecs_l[2] + spec.seg_vecs_l[3],
                    spec.phalanx_radii_m[2] * scale,
                ),
            }
        } else if num_bones == 3 && digit_idx > 0 && k == 2 {
            // Merge the distal tip pad length into segment 2 in 3-phalanx mode so physical
            // fingertip reach matches real anatomy regardless of bone count.
            (
                spec.seg_vecs_l[2] + spec.seg_vecs_l[3],
                spec.phalanx_radii_m[k] * scale,
            )
        } else {
            (spec.seg_vecs_l[k], spec.phalanx_radii_m[k] * scale)
        };
        let seg_local = Vec3::new(raw_seg_l.x * side_sign, raw_seg_l.y, raw_seg_l.z) * scale;
        let next_pos = pos + accum_rot * seg_local;
        let mid_pos = 0.5 * (pos + next_pos);

        let c_mid = sdf.signed_distance(mid_pos) - phalanx_r;
        let c_end = sdf.signed_distance(next_pos) - phalanx_r;
        let seg_c = if skip_proximal_mid && digit_idx > 0 && k == base_joint_idx {
            c_end
        } else {
            c_mid.min(c_end)
        };
        seg_clearances[k] = seg_clearances[k].min(seg_c);
        min_clearance = min_clearance.min(seg_c);
        if let Some(out) = surface_out.as_deref_mut() {
            out.push(next_pos, phalanx_r);
        }
        pos = next_pos;
    }

    (min_clearance, local_quats, seg_clearances)
}

/// Evaluate digit FK in `SKEL_{L,R}_Hand` space for a coupled total curl angle, returning
/// `(min_clearance_m, local_quats)`.
///
/// `min_clearance_m` is the minimum `(SDF(p) - phalanx_radius)` across all phalanx midpoints and
/// distal ends, so `min_clearance_m >= 0.0` guarantees zero interpenetration along the entire finger.
#[allow(clippy::too_many_arguments)]
fn eval_digit_fk_clearance(
    digit_idx: usize,
    spec: &DigitSpec,
    side_sign: f32,
    scale: f32,
    num_bones: usize,
    prior: &DigitSynergyPrior,
    total_curl_rad: f32,
    sdf: &HandLocalPropSdf,
    skip_proximal_mid: bool,
) -> (f32, [Quat; 4]) {
    let joint_angles = curl_rad_to_joint_angles(digit_idx, num_bones, total_curl_rad);
    let (min_c, quats, _) = eval_digit_fk_angles(
        digit_idx,
        spec,
        side_sign,
        scale,
        num_bones,
        prior,
        &joint_angles,
        sdf,
        skip_proximal_mid,
        None,
    );
    (min_c, quats)
}

/// Anatomical upper flexion limit (radians) for individual joint `k` during progressive distal wrap.
fn distal_joint_max_flex_rad(digit_idx: usize, num_bones: usize, joint_idx: usize) -> f32 {
    if digit_idx == 0 {
        match joint_idx {
            1 => 55.0_f32.to_radians(),
            2 => 72.0_f32.to_radians(),
            _ => 30.0_f32.to_radians(),
        }
    } else {
        let base_joint_idx = if num_bones == 4 { 1 } else { 0 };
        if joint_idx == base_joint_idx + 1 {
            96.0_f32.to_radians() // PIP
        } else {
            72.0_f32.to_radians() // DIP
        }
    }
}

/// Progressively wrap distal phalanges (PIP -> DIP, or thumb MCP -> IP) around curved or tapered
/// surfaces after the coupled first-contact solve stops on a proximal phalanx.
#[allow(clippy::too_many_arguments)]
fn refine_digit_distal_wrap(
    digit_idx: usize,
    spec: &DigitSpec,
    side_sign: f32,
    scale: f32,
    num_bones: usize,
    prior: &DigitSynergyPrior,
    joint_angles: &mut [f32; 4],
    sdf: &HandLocalPropSdf,
    skip_proximal_mid: bool,
    target_clearance_m: f32,
) {
    let base_joint_idx = if digit_idx > 0 && num_bones == 4 { 1 } else { 0 };
    for j in (base_joint_idx + 1)..num_bones {
        let max_j = distal_joint_max_flex_rad(digit_idx, num_bones, j);
        let start_j = joint_angles[j];
        if start_j >= max_j - 1e-3 {
            continue;
        }
        let eval_distal = |ang: f32| -> f32 {
            let mut probe = *joint_angles;
            probe[j] = ang;
            let (_, _, segs) = eval_digit_fk_angles(
                digit_idx,
                spec,
                side_sign,
                scale,
                num_bones,
                prior,
                &probe,
                sdf,
                skip_proximal_mid,
                None,
            );
            segs[j..num_bones]
                .iter()
                .copied()
                .fold(f32::INFINITY, f32::min)
        };
        let start_c = eval_distal(start_j);
        if start_c <= target_clearance_m + 0.0012 * scale {
            continue;
        }
        const STEPS: usize = 8;
        let step = (max_j - start_j) / STEPS as f32;
        let mut prev_a = start_j;
        let mut best_a = start_j;
        let mut best_c = start_c;
        let mut hit = false;
        for s in 1..=STEPS {
            let curr_a = start_j + step * s as f32;
            let c_curr = eval_distal(curr_a);
            if c_curr <= target_clearance_m {
                joint_angles[j] =
                    bisect_last_clear_curl(&eval_distal, prev_a, curr_a, target_clearance_m);
                hit = true;
                break;
            }
            if c_curr < best_c {
                best_c = c_curr;
                best_a = curr_a;
            }
            prev_a = curr_a;
        }
        if !hit && best_c < start_c - 0.002 * scale && best_c <= 0.012 * scale {
            // Distal phalanx wraps around a curved shoulder/far side within 12 mm without clipping.
            let gentle_cap = (start_j + 32.0_f32.to_radians()).min(max_j);
            joint_angles[j] = best_a.min(gentle_cap);
        }
    }
}

/// Result of the per-digit first-contact curl search.
#[derive(Debug, Clone, Copy)]
struct DigitCurlSolve {
    /// Solved total flexion (radians), on the non-penetrating side of first contact.
    curl_rad: f32,
    /// `true` when the digit closed onto the prop surface; `false` when it cleared the prop
    /// across its whole sweep and rests at the synergy fallback curl.
    touches_prop: bool,
}

/// Bisect `[lo, hi]` (clear at `lo`, touching at `hi`) down to the last clear curl.
fn bisect_last_clear_curl(
    eval_clearance: &impl Fn(f32) -> f32,
    mut lo: f32,
    mut hi: f32,
    target_clearance_m: f32,
) -> f32 {
    for _ in 0..10 {
        let mid = 0.5 * (lo + hi);
        if eval_clearance(mid) > target_clearance_m {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Find the first curl in `[min_rad, max_rad]` at which a digit touches the prop.
///
/// `eval_clearance(curl_rad)` is the digit's minimum skin-to-surface clearance (meters).
fn solve_digit_first_contact_curl(
    eval_clearance: impl Fn(f32) -> f32,
    min_rad: f32,
    max_rad: f32,
    fallback_curl_rad: f32,
    target_clearance_m: f32,
) -> DigitCurlSolve {
    let c_lo = eval_clearance(min_rad);
    if c_lo <= target_clearance_m {
        // Already touching at `min_rad`: bracket downward from `-12 deg`, then `-28 deg`
        // extension, so even oversized or steeply tapered props yield zero interpenetration.
        let ext_lo = (-12.0_f32).to_radians();
        let wide_ext_lo = (-28.0_f32).to_radians();
        let curl_rad = if eval_clearance(ext_lo) > target_clearance_m {
            bisect_last_clear_curl(&eval_clearance, ext_lo, min_rad, target_clearance_m)
        } else if eval_clearance(wide_ext_lo) > target_clearance_m {
            bisect_last_clear_curl(&eval_clearance, wide_ext_lo, ext_lo, target_clearance_m)
        } else {
            wide_ext_lo
        };
        return DigitCurlSolve {
            curl_rad,
            touches_prop: true,
        };
    }

    // Coarse sweep to find the FIRST surface contact bracket `[lo, hi]`.
    const COARSE_STEPS: usize = 12;
    let step = (max_rad - min_rad) / COARSE_STEPS as f32;
    let mut prev_r = min_rad;
    let mut best_r = min_rad;
    let mut best_c = c_lo;
    for s in 1..=COARSE_STEPS {
        let curr_r = min_rad + step * s as f32;
        let c_curr = eval_clearance(curr_r);
        if c_curr <= target_clearance_m {
            // Exact 10-iteration bisection on the first-contact bracket (< 0.02 deg precision),
            // keeping the conservative non-penetrating bound.
            return DigitCurlSolve {
                curl_rad: bisect_last_clear_curl(
                    &eval_clearance,
                    prev_r,
                    curr_r,
                    target_clearance_m,
                ),
                touches_prop: true,
            };
        }
        if c_curr < best_c {
            best_c = c_curr;
            best_r = curr_r;
        }
        prev_r = curr_r;
    }

    // Digit clears the prop across the whole sweep (e.g., pinky in PinchNeck or very short
    // prop): rest at the synergy prior curl while guaranteeing zero clip.
    let natural = fallback_curl_rad.clamp(min_rad, max_rad);
    let curl_rad = if eval_clearance(natural) >= target_clearance_m {
        natural
    } else {
        best_r
    };
    DigitCurlSolve {
        curl_rad,
        touches_prop: false,
    }
}

/// How far to move a prop in 3D `(X, Y, Z)` hand space so its surface clears the palm skin
/// and its axis stays centered within the palm pad instead of sinking into or drifting off the hand.
///
/// An explicit attach pose is authored against a prop of some assumed size. When the prop the
/// game actually spawns is thicker or offset from the palm pad, the same pose leaves it sunk
/// into the hand or shifted sideways and the fingers are then solved against a surface that is not
/// where it is drawn. A prop that is already clear of the palm (or intentionally piercing > 45 mm)
/// is left untouched.
fn palm_seat_shift(sdf: &HandLocalPropSdf, side_sign: f32, scale: f32, pressure: f32) -> Vec3 {
    // Soft tissue gives a little under grip pressure; match the procedural seat's allowance.
    let allowed_overlap_m = 0.0012 * pressure * scale;
    let palm_z = PALM_VENTRAL_SKIN_Z_M * scale;

    let max_overlap = |probe_sdf: &HandLocalPropSdf| -> f32 {
        let mut overlap = 0.0_f32;
        for x in PALM_SEAT_SAMPLE_X_M {
            for y in PALM_SEAT_SAMPLE_Y_M {
                let p = Vec3::new(x * side_sign * scale, y * scale, palm_z);
                overlap = overlap.max(-probe_sdf.signed_distance(p));
            }
        }
        overlap
    };

    let initial_overlap = max_overlap(sdf);
    if !initial_overlap.is_finite() || initial_overlap <= allowed_overlap_m + 1e-5 {
        return Vec3::ZERO;
    }

    // 1. Optional radial (X, Y) palm-pad centering when deeply buried (> 22 mm) or when the
    //    prop axis lies > 15 mm outside the palm-pad box in (X, Y).
    let mut seated = sdf.clone();
    let mut total_shift = Vec3::ZERO;
    let pad_x_min = PALM_SEAT_SAMPLE_X_M[0] * side_sign * scale;
    let pad_x_max = PALM_SEAT_SAMPLE_X_M[2] * side_sign * scale;
    let (x_lo, x_hi) = (pad_x_min.min(pad_x_max), pad_x_min.max(pad_x_max));
    let (y_lo, y_hi) = (
        PALM_SEAT_SAMPLE_Y_M[0] * scale,
        PALM_SEAT_SAMPLE_Y_M[2] * scale,
    );
    let pad_center = Vec3::new(0.5 * (x_lo + x_hi), 0.5 * (y_lo + y_hi), palm_z);
    let prop_axis = (sdf.rot_in_hand * sdf.principal_axis_local).normalize_or(Vec3::NEG_Y);
    let t_closest = (pad_center - sdf.centroid_in_hand).dot(prop_axis);
    let half_len = 0.5 * sdf.length_m;
    let axis_pt = sdf.centroid_in_hand + prop_axis * t_closest.clamp(-half_len, half_len);
    let out_x = if axis_pt.x < x_lo {
        x_lo - axis_pt.x
    } else if axis_pt.x > x_hi {
        x_hi - axis_pt.x
    } else {
        0.0
    };
    let out_y = if axis_pt.y < y_lo {
        y_lo - axis_pt.y
    } else if axis_pt.y > y_hi {
        y_hi - axis_pt.y
    } else {
        0.0
    };
    let radial_out_dist = out_x.hypot(out_y);
    let deeply_buried = initial_overlap > 0.022 * scale;
    if radial_out_dist > 0.015 * scale || deeply_buried {
        let xy_shift = if radial_out_dist > 0.015 * scale {
            Vec3::new(out_x, out_y, 0.0)
        } else {
            Vec3::new(pad_center.x - axis_pt.x, pad_center.y - axis_pt.y, 0.0)
        }
        .clamp_length_max(PALM_SEAT_MAX_SHIFT_M * scale);
        total_shift += xy_shift;
        seated.centroid_in_hand = sdf.centroid_in_hand + total_shift;
    }

    // 2. Push out along palm normal (`-Z`) until the deepest palm sample clears `allowed_overlap_m`.
    // The overlap at a sample that is not directly over the prop's axis is less than the push
    // needed to clear it, so repeat until the deepest sample is clear.
    for _ in 0..6 {
        let overlap_m = max_overlap(&seated);
        if !overlap_m.is_finite() || overlap_m <= allowed_overlap_m + 1e-5 {
            break;
        }
        total_shift += Vec3::NEG_Z * (overlap_m - allowed_overlap_m);
        if total_shift.length() > PALM_SEAT_MAX_SHIFT_M * scale {
            return Vec3::ZERO;
        }
        seated.centroid_in_hand = sdf.centroid_in_hand + total_shift;
    }
    total_shift
}

/// Construct a [`PropGeometry`] from a live [`AttachedPropSnapshot`] if measured, else from the
/// socket's authored `prop_dimensions_m` / `prop_pivot_local_m`, falling back to `entry_radius_m`.
pub fn build_prop_geometry_for_socket(
    socket: Option<&SocketSpec>,
    measured: Option<&AttachedPropSnapshot>,
    prop_name: &str,
) -> PropGeometry {
    if let Some(m) = measured {
        let has_min_max = m
            .min_local
            .iter()
            .zip(m.max_local.iter())
            .any(|(&a, &b)| (b - a).abs() > 1e-4);
        if has_min_max {
            return PropGeometry::from_min_max(
                prop_name,
                m.prop_hash as u32,
                m.min_local,
                m.max_local,
            );
        }
        let he = m.bounds_half_extents;
        return PropGeometry::from_min_max(
            prop_name,
            m.prop_hash as u32,
            [-he[0], -he[1], -he[2]],
            he,
        );
    }
    if let Some(dims) = socket.and_then(|s| s.prop_dimensions_m) {
        if dims.iter().all(|v| v.is_finite() && *v > 1e-4) {
            let hx = 0.5 * dims[0];
            let hy = 0.5 * dims[1];
            let hz = 0.5 * dims[2];
            let piv = socket
                .and_then(|s| s.prop_pivot_local_m)
                .filter(|p| p.iter().all(|v| v.is_finite()))
                .unwrap_or([0.0; 3]);
            let name = socket
                .and_then(|s| s.prop_model.as_deref())
                .unwrap_or(prop_name);
            let hash = if name.is_empty() {
                0
            } else {
                hash_canonical_str(name) as u32
            };
            return PropGeometry::from_min_max(
                name,
                hash,
                [piv[0] - hx, piv[1] - hy, piv[2] - hz],
                [piv[0] + hx, piv[1] + hy, piv[2] + hz],
            );
        }
    }
    let r = socket
        .and_then(|s| s.entry_radius_m)
        .unwrap_or(0.022)
        .clamp(0.008, 0.08);
    PropGeometry::from_min_max(prop_name, 0, [-r, -r, -0.06], [r, r, 0.06])
}

/// Compute a deep palm/thumb-web seated prop `(offset_in_socket_m, rot_in_socket)` in
/// `PH_{L,R}_Hand` space using the grip-station radius along `segment_radii_base_to_tip_m`
/// (rather than floating on the prop's max AABB bounding edge) and optional calibrated hand geometry.
pub fn compute_palm_seated_prop_pose(
    req: &GraspRequest,
    segment_radii_base_to_tip_m: &[f32],
    calibrated: Option<&CalibratedHandGeometry>,
) -> ([f32; 3], Quat) {
    compute_palm_seated_prop_pose_with_station(
        req,
        segment_radii_base_to_tip_m,
        calibrated,
        None,
        None,
    )
}

/// Station-parameterized variant of [`compute_palm_seated_prop_pose`] supporting explicit
/// normalized `grip_station_fraction` (`[0.0, 1.0]`, default archetype shift when `None`)
/// and calibrated `PH_{L,R}_Hand` proximity clamping (`dist(PH, axis) <= grip_radius_m + 3 mm`).
pub fn compute_palm_seated_prop_pose_with_station(
    req: &GraspRequest,
    segment_radii_base_to_tip_m: &[f32],
    calibrated: Option<&CalibratedHandGeometry>,
    grip_station_fraction: Option<f32>,
    _tip_station_m: Option<f32>,
) -> ([f32; 3], Quat) {
    let params = sanitize_grasp_params(req);
    let side_sign = params.side_sign;
    let scale = params.scale;
    let ph_pos_in_hand = resolve_ph_pos_in_hand(side_sign, scale, calibrated);
    let ph_rot_in_hand = resolve_ph_rot_in_hand(calibrated);
    let palm_skin_z = PALM_VENTRAL_SKIN_Z_M * scale;
    let palm_compliance = 0.0012 * params.pressure * scale;

    let (desired_axis_in_hand, default_axial_shift_m) =
        archetype_axis_and_shift(req.archetype, side_sign, params.length_m);
    let axial_grasp_shift_m = grip_station_fraction
        .filter(|v| v.is_finite())
        .map(|f| (f.clamp(0.0, 1.0) - 0.5) * params.length_m)
        .unwrap_or(default_axial_shift_m);
    let grip_radius_m = grip_station_radius_m(
        &params,
        req.archetype,
        axial_grasp_shift_m,
        segment_radii_base_to_tip_m,
    );

    let mut grasp_center_in_hand = match req.archetype {
        GraspArchetype::CylinderWrap => {
            let x_c = side_sign * (0.058 * scale + 0.30 * grip_radius_m).min(0.078 * scale);
            let y_c = -0.006 * scale;
            let z_c = palm_skin_z - grip_radius_m - 0.001 * scale + palm_compliance;
            Vec3::new(x_c, y_c, z_c)
        }
        GraspArchetype::PinchNeck => {
            let x_c = side_sign * (0.074 * scale + 0.28 * grip_radius_m).min(0.094 * scale);
            let y_c = -0.024 * scale;
            let z_c = -0.026 * scale - grip_radius_m * 0.90;
            Vec3::new(x_c, y_c, z_c)
        }
        GraspArchetype::HandleGrip => {
            let x_c = side_sign * (0.058 * scale + 0.30 * grip_radius_m).min(0.078 * scale);
            let y_c = -0.004 * scale;
            let z_c = palm_skin_z - grip_radius_m - 0.001 * scale + palm_compliance;
            Vec3::new(x_c, y_c, z_c)
        }
        GraspArchetype::PalmCup => {
            let eff_r = grip_radius_m.max(params.cup_thickness);
            let x_c = side_sign * (0.060 * scale + 0.28 * eff_r).min(0.082 * scale);
            let y_c = -0.004 * scale;
            let z_c = palm_skin_z - eff_r - 0.003 * scale + palm_compliance;
            Vec3::new(x_c, y_c, z_c)
        }
    };

    if let Some(cal) = calibrated {
        let cal_delta_l = if req.archetype == GraspArchetype::PinchNeck {
            let canon_web = 0.5 * (DIGIT_SPECS[0].base_pos_l + DIGIT_SPECS[1].base_pos_l);
            let cal_thumb = sanitize_vec3(cal.digits[0].base_pos_l, DIGIT_SPECS[0].base_pos_l);
            let cal_index = sanitize_vec3(cal.digits[1].base_pos_l, DIGIT_SPECS[1].base_pos_l);
            0.5 * (cal_thumb + cal_index) - canon_web
        } else {
            let canon_mcp = 0.25
                * (DIGIT_SPECS[1].base_pos_l
                    + DIGIT_SPECS[2].base_pos_l
                    + DIGIT_SPECS[3].base_pos_l
                    + DIGIT_SPECS[4].base_pos_l);
            let cal_mcp = 0.25
                * (sanitize_vec3(cal.digits[1].base_pos_l, DIGIT_SPECS[1].base_pos_l)
                    + sanitize_vec3(cal.digits[2].base_pos_l, DIGIT_SPECS[2].base_pos_l)
                    + sanitize_vec3(cal.digits[3].base_pos_l, DIGIT_SPECS[3].base_pos_l)
                    + sanitize_vec3(cal.digits[4].base_pos_l, DIGIT_SPECS[4].base_pos_l));
            cal_mcp - canon_mcp
        };
        grasp_center_in_hand +=
            Vec3::new(side_sign * cal_delta_l.x, cal_delta_l.y, cal_delta_l.z) * scale;

        // When calibrated PH_{L,R}_Hand position is provided (e.g. RDR2 `[-0.075, 0.0, 0.0]`),
        // ensure the seated prop axis passes within `grip_radius_m + 3 mm` of PH_{L,R}_Hand.
        if cal.ph_socket_local_m.is_some() {
            let axis = desired_axis_in_hand.normalize_or(Vec3::NEG_Y);
            let delta = grasp_center_in_hand - ph_pos_in_hand;
            let perp = delta - axis * delta.dot(axis);
            let perp_len = perp.length();
            let max_axis_dist = grip_radius_m + 0.0025 * scale;
            if perp_len > max_axis_dist && perp_len > 1e-6 {
                let pull = perp - perp * (max_axis_dist / perp_len);
                grasp_center_in_hand -= pull;
            }
        }
    }

    let prop_rot_in_hand = safe_rotation_arc(params.principal_axis_local, desired_axis_in_hand);
    let grasp_point_prop_local =
        params.pivot_offset_local + params.principal_axis_local * axial_grasp_shift_m;
    let origin_in_hand = grasp_center_in_hand - prop_rot_in_hand * grasp_point_prop_local;
    let inv_ph_rot = ph_rot_in_hand.conjugate();
    let origin_in_socket = inv_ph_rot * (origin_in_hand - ph_pos_in_hand);
    let prop_rot_in_socket = (inv_ph_rot * prop_rot_in_hand).normalize();
    (origin_in_socket.to_array(), prop_rot_in_socket)
}

/// Synthesize a physically valid, zero-interpenetration grasp for any [`PropGeometry`]
/// and [`GraspArchetype`] in canonical `PH_{L,R}_Hand` and `SKEL_{L,R}_Hand` frames.
pub fn synthesize_grasp(req: &GraspRequest) -> SynthesizedGrasp {
    synthesize_grasp_at_pose(req, None)
}

/// Synthesize a physically valid, zero-interpenetration grasp around either the procedural
/// palm-contact prop placement (`explicit_prop_pose_in_hand == None`) or an explicitly attached
/// canonical hand-space prop `(centroid_in_hand_m, rot_in_hand)` from a `prop_attach` keyframe.
pub fn synthesize_grasp_at_pose(
    req: &GraspRequest,
    explicit_prop_pose_in_hand: Option<([f32; 3], Quat)>,
) -> SynthesizedGrasp {
    synthesize_grasp_calibrated(req, explicit_prop_pose_in_hand, &[], None)
}

/// Synthesize a physically valid, zero-interpenetration grasp with optional piecewise-linear
/// tapered prop station radii (`segment_radii_base_to_tip_m` ordered base -> shoulder -> neck -> tip)
/// and optional calibrated live-rig hand geometry (`calibrated_hand`) overriding `DIGIT_SPECS`
/// and the `PH_{L,R}_Hand` socket position.
pub fn synthesize_grasp_calibrated(
    req: &GraspRequest,
    explicit_prop_pose_in_hand: Option<([f32; 3], Quat)>,
    segment_radii_base_to_tip_m: &[f32],
    calibrated_hand: Option<&CalibratedHandGeometry>,
) -> SynthesizedGrasp {
    synthesize_grasp_with_station(
        req,
        explicit_prop_pose_in_hand,
        segment_radii_base_to_tip_m,
        calibrated_hand,
        None,
        None,
    )
}

/// Station-parameterized variant of [`synthesize_grasp_calibrated`] accepting optional
/// `grip_station_fraction` (`[0.0, 1.0]`) and `tip_station_m` (meters from prop base).
pub fn synthesize_grasp_with_station(
    req: &GraspRequest,
    explicit_prop_pose_in_hand: Option<([f32; 3], Quat)>,
    segment_radii_base_to_tip_m: &[f32],
    calibrated_hand: Option<&CalibratedHandGeometry>,
    grip_station_fraction: Option<f32>,
    tip_station_m: Option<f32>,
) -> SynthesizedGrasp {
    let params = sanitize_grasp_params(req);
    let side_sign = params.side_sign;
    let scale = params.scale;
    let pressure = params.pressure;
    let ph_pos_in_hand = resolve_ph_pos_in_hand(side_sign, scale, calibrated_hand);
    let ph_rot_in_hand = resolve_ph_rot_in_hand(calibrated_hand);
    let inv_ph_rot = ph_rot_in_hand.conjugate();

    let mut palm_seat_shift_in_hand = Vec3::ZERO;
    let explicit_pose = explicit_prop_pose_in_hand
        .and_then(|(c, q)| {
            let cv = Vec3::from_array(c);
            (cv.is_finite() && q.is_finite() && q.length_squared() > 1e-8)
                .then(|| (cv, q.normalize()))
        })
        .map(|(centroid_in_hand, rot_in_hand)| {
            // 1. Seat the prop as measured against the palm before anything is solved around it.
            palm_seat_shift_in_hand = palm_seat_shift(
                &HandLocalPropSdf {
                    archetype: req.archetype,
                    centroid_in_hand,
                    rot_in_hand,
                    principal_axis_local: params.principal_axis_local,
                    half_extents: params.half_extents,
                    radius_m: params.radius_m,
                    length_m: params.length_m,
                    segment_radii_base_to_tip_m: segment_radii_base_to_tip_m.to_vec(),
                },
                side_sign,
                scale,
                pressure,
            );
            (centroid_in_hand + palm_seat_shift_in_hand, rot_in_hand)
        });

    let tip_axial_from_centroid = tip_station_m
        .filter(|v| v.is_finite())
        .map(|s| s.clamp(0.0, params.length_m) - 0.5 * params.length_m)
        .unwrap_or(0.5 * params.length_m);

    let (
        prop_origin_in_socket,
        prop_rot_in_socket,
        prop_centroid_in_hand,
        prop_rot_in_hand,
        prop_tip_offset_in_hand,
        prop_tip_rot_in_hand,
    ) = if let Some((centroid_in_hand, rot_in_hand)) = explicit_pose {
        let prop_axis_in_hand =
            (rot_in_hand * params.principal_axis_local).normalize_or(Vec3::NEG_Y);
        let tip_offset_in_hand =
            centroid_in_hand + prop_axis_in_hand * tip_axial_from_centroid;
        let tip_rot_in_hand = build_tip_frame_from_axis(prop_axis_in_hand, side_sign);
        let origin_in_socket = inv_ph_rot
            * ((centroid_in_hand - ph_pos_in_hand) - rot_in_hand * params.pivot_offset_local);
        let rot_in_socket = (inv_ph_rot * rot_in_hand).normalize();
        (
            origin_in_socket,
            rot_in_socket,
            centroid_in_hand,
            rot_in_hand,
            tip_offset_in_hand,
            tip_rot_in_hand,
        )
    } else {
        let (origin_arr, prop_rot_in_socket) = compute_palm_seated_prop_pose_with_station(
            req,
            segment_radii_base_to_tip_m,
            calibrated_hand,
            grip_station_fraction,
            tip_station_m,
        );
        let origin_in_socket = Vec3::from_array(origin_arr);
        let prop_rot_in_hand = (ph_rot_in_hand * prop_rot_in_socket).normalize();
        let prop_axis_in_hand =
            (prop_rot_in_hand * params.principal_axis_local).normalize_or(Vec3::NEG_Y);
        let centroid_in_hand = ph_pos_in_hand
            + ph_rot_in_hand * origin_in_socket
            + prop_rot_in_hand * params.pivot_offset_local;
        let tip_offset_in_hand =
            centroid_in_hand + prop_axis_in_hand * tip_axial_from_centroid;
        let tip_rot_in_hand = build_tip_frame_from_axis(prop_axis_in_hand, side_sign);
        (
            origin_in_socket,
            prop_rot_in_socket,
            centroid_in_hand,
            prop_rot_in_hand,
            tip_offset_in_hand,
            tip_rot_in_hand,
        )
    };

    // 2. Analytic hand-local prop SDF (with optional multi-station taper).
    let sdf = HandLocalPropSdf {
        archetype: req.archetype,
        centroid_in_hand: prop_centroid_in_hand,
        rot_in_hand: prop_rot_in_hand,
        principal_axis_local: params.principal_axis_local,
        half_extents: params.half_extents,
        radius_m: params.radius_m,
        length_m: params.length_m,
        segment_radii_base_to_tip_m: segment_radii_base_to_tip_m.to_vec(),
    };

    let (_, default_axial_shift_m) =
        archetype_axis_and_shift(req.archetype, side_sign, params.length_m);
    let axial_shift_m = grip_station_fraction
        .filter(|v| v.is_finite())
        .map(|f| (f.clamp(0.0, 1.0) - 0.5) * params.length_m)
        .unwrap_or(default_axial_shift_m);
    let grip_radius_m = grip_station_radius_m(
        &params,
        req.archetype,
        axial_shift_m,
        segment_radii_base_to_tip_m,
    );

    // 3. Hybrid Synergy Prior + 10-Iteration Analytic Bisection per digit.
    let total_bones_cap = if req.has_four_phalanx_fingers { 19 } else { 15 };
    let mut finger_overrides = Vec::with_capacity(total_bones_cap);
    let mut finger_curls_deg = [0.0_f32; 5];
    let mut active_curled_finger_bones = 0usize;
    let mut max_penetration_m = 0.0_f32;

    // Tiny surface contact tolerance: stops phalanx skin cleanly on the prop surface
    // (`SDF - phalanx_r >= -0.0004 m`, strictly guaranteeing `SDF >= -0.001 m`!).
    let target_clearance_m = 0.0002 * scale;
    let mut hand_extent = HandAxialExtent::default();

    for (digit_idx, out_curl_deg) in finger_curls_deg.iter_mut().enumerate() {
        let spec = resolve_digit_spec(digit_idx, calibrated_hand);
        let num_bones = if digit_idx == 0 {
            3
        } else if req.has_four_phalanx_fingers {
            4
        } else {
            3
        };
        let max_rad = spec.max_curl_deg.to_radians();
        let solve_at = |thumb_abduct_bias_deg: f32| -> (DigitSynergyPrior, DigitCurlSolve) {
            let prior = build_digit_synergy_prior(
                digit_idx,
                &spec,
                req.archetype,
                side_sign,
                pressure,
                grip_radius_m,
                scale,
                thumb_abduct_bias_deg,
            );
            let mut min_rad = prior.min_curl_rad.min(max_rad);
            if digit_idx > 0 && eval_digit_fk_clearance(
                digit_idx,
                &spec,
                side_sign,
                scale,
                num_bones,
                &prior,
                min_rad,
                &sdf,
                explicit_pose.is_some(),
            )
            .0 < target_clearance_m
            {
                min_rad = (-25.0_f32).to_radians();
            }
            let solve = solve_digit_first_contact_curl(
                |curl_rad: f32| -> f32 {
                    eval_digit_fk_clearance(
                        digit_idx,
                        &spec,
                        side_sign,
                        scale,
                        num_bones,
                        &prior,
                        curl_rad,
                        &sdf,
                        explicit_pose.is_some(),
                    )
                    .0
                },
                min_rad,
                max_rad,
                prior.fallback_curl_rad,
                target_clearance_m,
            );
            (prior, solve)
        };

        let (mut prior, mut solve) = solve_at(0.0);
        if digit_idx == 0 && !solve.touches_prop {
            // Flexion only swings the thumb within the plane its opposition angle sets. A prop
            // outside that plane is not reached at any curl, and the thumb would hang beside it
            // at the fallback curl. Re-aim the opposition until flexion closes on the surface;
            // keep the archetype prior when the prop is out of reach entirely.
            for bias_deg in THUMB_OPPOSITION_SEARCH_BIAS_DEG {
                let (candidate_prior, candidate) = solve_at(bias_deg);
                if candidate.touches_prop {
                    prior = candidate_prior;
                    solve = candidate;
                    break;
                }
            }
        }
        let solved_rad = solve.curl_rad;
        let mut joint_angles = curl_rad_to_joint_angles(digit_idx, num_bones, solved_rad);
        if solve.touches_prop {
            refine_digit_distal_wrap(
                digit_idx,
                &spec,
                side_sign,
                scale,
                num_bones,
                &prior,
                &mut joint_angles,
                &sdf,
                explicit_pose.is_some(),
                target_clearance_m,
            );
        }

        let mut digit_surface = DigitSurfaceSamples::default();
        let (final_clearance_m, local_quats, _) = eval_digit_fk_angles(
            digit_idx,
            &spec,
            side_sign,
            scale,
            num_bones,
            &prior,
            &joint_angles,
            &sdf,
            explicit_pose.is_some(),
            Some(&mut digit_surface),
        );
        for i in 0..digit_surface.count {
            hand_extent.push_sample(
                digit_surface.points[i],
                digit_surface.radii[i],
                digit_idx as u8,
            );
        }
        let pen_m = (-final_clearance_m).max(0.0);
        if pen_m > max_penetration_m {
            max_penetration_m = pen_m;
        }
        *out_curl_deg = joint_angles[..num_bones]
            .iter()
            .sum::<f32>()
            .to_degrees();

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

    // 4. Palm skin pad (the same samples the palm seat clears) closes the hand surface between
    //    the knuckles and the wrist crease.
    let palm_z = PALM_VENTRAL_SKIN_Z_M * scale;
    for x in PALM_SEAT_SAMPLE_X_M {
        for y in PALM_SEAT_SAMPLE_Y_M {
            hand_extent.push_sample(
                Vec3::new(x * side_sign * scale, y * scale, palm_z),
                0.0,
                HAND_PART_PALM,
            );
        }
    }
    let prop_axis_in_hand =
        (prop_rot_in_hand * params.principal_axis_local).normalize_or(Vec3::NEG_Y);
    let prop_base_in_hand = prop_centroid_in_hand - prop_axis_in_hand * (0.5 * params.length_m);
    hand_extent.measure_along_prop(prop_base_in_hand, prop_axis_in_hand, params.length_m);
    hand_extent.grip_station_from_base_m = explicit_pose
        .is_none()
        .then_some(axial_shift_m + 0.5 * params.length_m);

    let prop_centroid_in_socket = inv_ph_rot * (prop_centroid_in_hand - ph_pos_in_hand);
    SynthesizedGrasp {
        prop_offset_in_socket_m: prop_origin_in_socket.to_array(),
        prop_rot_in_socket,
        prop_centroid_in_socket_m: prop_centroid_in_socket.to_array(),
        prop_centroid_in_hand_m: prop_centroid_in_hand.to_array(),
        prop_rot_in_hand,
        prop_tip_offset_in_hand_m: prop_tip_offset_in_hand.to_array(),
        prop_tip_rot_in_hand,
        finger_overrides,
        active_curled_finger_bones,
        max_finger_penetration_mm: max_penetration_m * 1000.0,
        finger_curls_deg,
        palm_seat_shift_in_hand_m: palm_seat_shift_in_hand.to_array(),
        hand_extent,
    }
}

/// What an insertion contact demands of the hand holding its probe.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InsertionClearanceDemand {
    /// Contact minimum insertion depth (m).
    pub min_depth_m: f32,
    /// Contact maximum insertion depth after the engine's own limits (authored depth, parent
    /// scale, radius shoulder stop), in meters.
    pub max_depth_m: f32,
    /// Clearance the hand's leading edge must keep in front of the entry plane (m).
    pub standoff_m: f32,
}

/// Grasp chosen for a held probe so the hand stays clear of the opening it feeds.
#[derive(Debug, Clone, PartialEq)]
pub struct InsertionGripPlan {
    pub grasp: SynthesizedGrasp,
    /// Authored (or archetype default) grip station, as a fraction of prop length from the base.
    pub preferred_station_fraction: Option<f32>,
    /// Station the plan seats the prop at (`None` for an explicitly authored prop pose).
    pub station_fraction: Option<f32>,
    pub min_depth_m: f32,
    /// Depth the contact asked for (after the engine's own limits).
    pub requested_max_depth_m: f32,
    /// Depth the contact may reach with this grasp (`<= requested_max_depth_m`).
    pub effective_max_depth_m: f32,
    pub standoff_m: f32,
    pub station_moved: bool,
    /// `true` when the prop is too short to keep the hand clear at the requested depth, so the
    /// depth was reduced to `free tip length - standoff`.
    pub depth_clamped: bool,
}

impl InsertionGripPlan {
    /// Signed distance from the hand's leading edge to the entry plane along the prop axis when
    /// the tip sits at `effective_max_depth_m` (positive = in front of the opening).
    pub fn hand_to_entry_clearance_at_max_depth_m(&self) -> f32 {
        self.grasp.hand_extent.free_tip_length_m - self.effective_max_depth_m
    }
}

/// Whether the fingers can wrap the prop at the grasp's station: across the four fingers' wrap
/// span the radius profile may not step by more than a fingertip's soft-tissue radius from the
/// radius at the station, or one finger rides on a shoulder/step instead of closing on the barrel.
fn grip_wrap_is_valid(grasp: &SynthesizedGrasp, radii_base_to_tip: &[f32], scale: f32) -> bool {
    let ext = &grasp.hand_extent;
    let len = ext.prop_length_m.max(1e-4);
    if radii_base_to_tip.len() < 2 {
        return true;
    }
    let Some(station) = ext.grip_station_from_base_m else {
        return true;
    };
    let fallback = radii_base_to_tip.iter().copied().fold(0.0_f32, f32::max);
    let r_station = sample_tapered_radius_base_to_tip(radii_base_to_tip, station / len, fallback);
    let tol = DIGIT_SPECS
        .iter()
        .flat_map(|d| d.phalanx_radii_m.iter().copied())
        .filter(|r| *r > 0.0)
        .fold(f32::INFINITY, f32::min)
        * scale;
    let [lo, hi] = ext.finger_span_from_base_m;
    (0..=8).all(|i| {
        let s = lo + (hi - lo) * (i as f32 / 8.0);
        let r = sample_tapered_radius_base_to_tip(radii_base_to_tip, s / len, fallback);
        (r - r_station).abs() <= tol + 1e-5
    })
}

/// Plan the grasp of a prop that is the probe of an insertion contact.
///
/// The hand's leading edge (see [`HandAxialExtent`]) must stay `demand.standoff_m` in front of
/// the entry plane when the tip is at `demand.max_depth_m`, i.e.
/// `free tip length >= max depth + standoff`. In order:
///
/// 1. The authored `grip_station_fraction` (or the archetype default) is a preference: when it
///    leaves too little prop free, the station slides toward the base, as far as the hand stays
///    fully on the prop and the fingers' wrap span stays on a uniform section of the radius
///    profile.
/// 2. If even the base-most valid station leaves too little free (or the pose is explicitly
///    authored and cannot slide), the contact's effective max depth is clamped to
///    `free tip length - standoff`, never below `demand.min_depth_m`.
///
/// Deterministic in its inputs, so a caller can decide it once per contact engagement.
pub fn plan_grasp_for_insertion(
    req: &GraspRequest,
    explicit_prop_pose_in_hand: Option<([f32; 3], Quat)>,
    segment_radii_base_to_tip_m: &[f32],
    calibrated_hand: Option<&CalibratedHandGeometry>,
    grip_station_fraction: Option<f32>,
    tip_station_m: Option<f32>,
    demand: InsertionClearanceDemand,
) -> InsertionGripPlan {
    plan_grasp_for_tangent(
        req, explicit_prop_pose_in_hand, segment_radii_base_to_tip_m,
        calibrated_hand, grip_station_fraction, tip_station_m, demand, 1.0,
    )
}

/// Nearest hand surface to the entry plane over all rolls about the prop.
/// Keep the raw axial extent intact for attachment and diagnostics.
pub(crate) fn projected_free_tip_m(grasp: &SynthesizedGrasp, cosine: f32) -> f32 {
    let axial = grasp.hand_extent.free_tip_length_m;
    if cosine >= 1.0 {
        return axial;
    }
    let sine = (1.0 - cosine * cosine).max(0.0).sqrt();
    let tip = Vec3::from_array(grasp.prop_tip_offset_in_hand_m);
    let axis = (grasp.prop_tip_rot_in_hand * Vec3::Y).normalize_or(Vec3::Y);
    grasp.hand_extent.samples().map(|(p, radius, _)| {
        let v = tip - p;
        let a = v.dot(axis);
        let b = (v - a * axis).length();
        a * cosine - b * sine - radius
    }).fold(axial, f32::min)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_grasp_for_tangent(
    req: &GraspRequest,
    explicit_prop_pose_in_hand: Option<([f32; 3], Quat)>,
    segment_radii_base_to_tip_m: &[f32],
    calibrated_hand: Option<&CalibratedHandGeometry>,
    grip_station_fraction: Option<f32>,
    tip_station_m: Option<f32>,
    demand: InsertionClearanceDemand,
    tangent_cos: f32,
) -> InsertionGripPlan {
    const EPS_M: f32 = 1e-4;
    let params = sanitize_grasp_params(req);
    let len = params.length_m;
    let synth = |fraction: f32| {
        synthesize_grasp_with_station(
            req,
            explicit_prop_pose_in_hand,
            segment_radii_base_to_tip_m,
            calibrated_hand,
            Some(fraction),
            tip_station_m,
        )
    };

    let min_depth_m = if demand.min_depth_m.is_finite() {
        demand.min_depth_m.max(0.0)
    } else {
        0.0
    };
    let requested_max_depth_m = if demand.max_depth_m.is_finite() {
        demand.max_depth_m.max(min_depth_m)
    } else {
        min_depth_m
    };
    let standoff_m = if demand.standoff_m.is_finite() {
        demand.standoff_m.max(0.0)
    } else {
        0.0
    };
    let need_free_m = requested_max_depth_m + standoff_m;

    let explicit = explicit_prop_pose_in_hand.is_some();
    let preferred_fraction = grip_station_fraction
        .filter(|v| v.is_finite())
        .map(|f| f.clamp(0.0, 1.0))
        .unwrap_or_else(|| {
            let (_, shift) = archetype_axis_and_shift(req.archetype, params.side_sign, len);
            (0.5 + shift / len.max(1e-4)).clamp(0.0, 1.0)
        });
    let mut grasp = if explicit {
        synthesize_grasp_with_station(
            req,
            explicit_prop_pose_in_hand,
            segment_radii_base_to_tip_m,
            calibrated_hand,
            grip_station_fraction,
            tip_station_m,
        )
    } else {
        synth(preferred_fraction)
    };
    let mut station_m = preferred_fraction * len;
    let mut station_moved = false;

    if !explicit {
        // Sliding the station by `d` slides the whole hand by `d` along a uniform section, so
        // step by the deficit (bounded by the hand's room to the base) and re-solve the fingers.
        for _ in 0..8 {
            let ext = grasp.hand_extent;
            let deficit = need_free_m - projected_free_tip_m(&grasp, tangent_cos);
            let room = ext.baseward_reach_from_base_m;
            if deficit <= EPS_M || room <= EPS_M || tangent_cos <= 0.0 {
                break;
            }
            let mut step = (deficit / tangent_cos).min(room);
            let mut accepted = None;
            for _ in 0..5 {
                let candidate_m = station_m - step;
                if candidate_m < 0.0 {
                    step *= 0.5;
                    continue;
                }
                let candidate = synth(candidate_m / len);
                let on_prop = candidate.hand_extent.baseward_reach_from_base_m >= -EPS_M;
                if on_prop
                    && grip_wrap_is_valid(&candidate, segment_radii_base_to_tip_m, params.scale)
                {
                    accepted = Some((candidate_m, candidate));
                    break;
                }
                step *= 0.5;
            }
            let Some((candidate_m, candidate)) = accepted else {
                break;
            };
            station_m = candidate_m;
            grasp = candidate;
            station_moved = true;
        }
    }

    let free_m = projected_free_tip_m(&grasp, tangent_cos);
    let mut effective_max_depth_m = requested_max_depth_m;
    let mut depth_clamped = false;
    if free_m - standoff_m < requested_max_depth_m - EPS_M {
        effective_max_depth_m = (free_m - standoff_m).max(min_depth_m);
        depth_clamped = true;
    }

    InsertionGripPlan {
        grasp,
        preferred_station_fraction: (!explicit).then_some(preferred_fraction),
        station_fraction: (!explicit).then_some(station_m / len.max(1e-4)),
        min_depth_m,
        requested_max_depth_m,
        effective_max_depth_m,
        standoff_m,
        station_moved,
        depth_clamped,
    }
}

/// Synthesize a natural resting human hand posture (gentle ulnar-graded curl + soft thumb
/// opposition) so scenes without a prop grasp or authored finger tracks never show flat,
/// splayed T-pose mannequin paddles.
pub fn synthesize_relaxed_hand_overrides(
    side: HandSide,
    has_four_phalanx_fingers: bool,
) -> Vec<BonePoseOverride> {
    let side_sign = match side {
        HandSide::Left => 1.0_f32,
        HandSide::Right => -1.0_f32,
    };
    // Subtle ulnar-graded curl (index -> pinky) matching resting human finger cascade.
    const RELAXED_CURL_DEG: [f32; 5] = [16.0, 24.0, 32.0, 40.0, 48.0];
    let cap = if has_four_phalanx_fingers { 19 } else { 15 };
    let mut overrides = Vec::with_capacity(cap);

    for (digit_idx, &curl_deg) in RELAXED_CURL_DEG.iter().enumerate() {
        let spec = resolve_digit_spec(digit_idx, None);
        let num_bones = if digit_idx == 0 {
            3
        } else if has_four_phalanx_fingers {
            4
        } else {
            3
        };
        let weights = digit_curl_weights(digit_idx, num_bones);
        let total_rad = curl_deg.to_radians();
        let (base_rot, flex_axis) = if digit_idx == 0 {
            let abduct = Quat::from_axis_angle(Vec3::Z, (18.0 * side_sign).to_radians());
            let opp = Quat::from_axis_angle(Vec3::X, (-22.0_f32).to_radians());
            let base = (abduct * opp).normalize();
            let axis = Vec3::new(0.28, -0.96 * side_sign, 0.0).normalize();
            (base, axis)
        } else {
            let splay_rad = (spec.rest_splay_deg * 0.35 * side_sign).to_radians();
            (
                Quat::from_axis_angle(Vec3::Z, splay_rad).normalize(),
                Vec3::new(0.0, side_sign, 0.0),
            )
        };
        let base_joint_idx = if digit_idx > 0 && num_bones == 4 { 1 } else { 0 };
        let bone_ids = match side {
            HandSide::Left => &spec.bone_ids_l,
            HandSide::Right => &spec.bone_ids_r,
        };
        for k in 0..num_bones {
            let local_q = if digit_idx > 0 && num_bones == 4 && k == 0 {
                if weights[0] > 1e-4 {
                    Quat::from_axis_angle(flex_axis, total_rad * weights[0]).normalize()
                } else {
                    Quat::IDENTITY
                }
            } else {
                let flex_q = Quat::from_axis_angle(flex_axis, total_rad * weights[k]);
                if k == base_joint_idx {
                    (base_rot * flex_q).normalize()
                } else {
                    flex_q.normalize()
                }
            };
            overrides.push(BonePoseOverride {
                bone_id: bone_ids[k],
                local_translation: None,
                local_rotation: Some(local_q.to_array()),
                local_scale: None,
                weight: 1.0,
            });
        }
    }
    overrides
}

/// Maximum angular back-off (degrees) applied when locally SDF-clamping artist-authored `.bclip`
/// finger tracks against a held prop (Epic #34 Decision #5b / Epic #35 contract).
pub const MAX_AUTHORED_FINGER_SDF_CLAMP_DEG: f32 = 15.0;

/// Returns `true` when `overrides` carries explicit artist-authored finger phalanx tracks for
/// `side` (either `>= 6` phalanx bones present on that hand, or `>= 3` phalanx bones with
/// non-identity rotation `> 1.0°`).
pub fn has_authored_finger_tracks(overrides: &[BonePoseOverride], side: HandSide) -> bool {
    let mut present = 0usize;
    let mut active = 0usize;
    for ov in overrides {
        if finger_bone_hand_side(ov.bone_id) != Some(side) {
            continue;
        }
        let Some(r) = ov.local_rotation else {
            continue;
        };
        let q = Quat::from_array(r);
        if !q.is_finite() || q.length_squared() <= 1e-6 {
            continue;
        }
        present += 1;
        if q.normalize().angle_between(Quat::IDENTITY).to_degrees() > 1.0 {
            active += 1;
        }
    }
    present >= 6 || active >= 3
}

/// Preserve artist-authored `.bclip` finger tracks verbatim whenever they clear the held prop's
/// analytic SDF (`sdf >= -0.001 m`), applying ONLY the minimum outward extension clamp
/// (`<= MAX_AUTHORED_FINGER_SDF_CLAMP_DEG = 15.0°`) on digits that penetrate the prop surface.
///
/// Returns `(clamped_overrides, clamped_digit_count, max_applied_clamp_deg)`.
pub fn clamp_authored_fingers_to_prop_sdf(
    req: &GraspRequest,
    prop_centroid_in_hand: [f32; 3],
    prop_rot_in_hand: Quat,
    segment_radii_base_to_tip_m: &[f32],
    calibrated_hand: Option<&CalibratedHandGeometry>,
    authored_overrides: &[BonePoseOverride],
) -> (Vec<BonePoseOverride>, usize, f32) {
    let params = sanitize_grasp_params(req);
    let side_sign = match req.side {
        HandSide::Left => 1.0_f32,
        HandSide::Right => -1.0_f32,
    };
    let scale = params.scale;
    let sdf = HandLocalPropSdf {
        archetype: req.archetype,
        centroid_in_hand: Vec3::from_array(prop_centroid_in_hand),
        rot_in_hand: if prop_rot_in_hand.is_finite() && prop_rot_in_hand.length_squared() > 1e-6 {
            prop_rot_in_hand.normalize()
        } else {
            Quat::IDENTITY
        },
        principal_axis_local: params.principal_axis_local,
        half_extents: params.half_extents,
        radius_m: params.radius_m,
        length_m: params.length_m,
        segment_radii_base_to_tip_m: segment_radii_base_to_tip_m.to_vec(),
    };
    let lookup_authored = |bone_id: u16| -> Quat {
        authored_overrides
            .iter()
            .find(|ov| ov.bone_id == bone_id)
            .and_then(|ov| ov.local_rotation)
            .map(Quat::from_array)
            .filter(|q| q.is_finite() && q.length_squared() > 1e-6)
            .map_or(Quat::IDENTITY, |q| q.normalize())
    };
    let max_clamp_rad = MAX_AUTHORED_FINGER_SDF_CLAMP_DEG.to_radians();
    let mut clamped_overrides = Vec::new();
    let mut clamped_digits = 0usize;
    let mut max_applied_deg = 0.0_f32;

    for digit_idx in 0..5 {
        let spec = resolve_digit_spec(digit_idx, calibrated_hand);
        let num_bones = if digit_idx == 0 {
            3
        } else if req.has_four_phalanx_fingers {
            4
        } else {
            3
        };
        let bone_ids = match req.side {
            HandSide::Left => &spec.bone_ids_l,
            HandSide::Right => &spec.bone_ids_r,
        };
        let base_quats: [Quat; 4] = [
            lookup_authored(bone_ids[0]),
            lookup_authored(bone_ids[1]),
            lookup_authored(bone_ids[2]),
            if num_bones == 4 {
                lookup_authored(bone_ids[3])
            } else {
                Quat::IDENTITY
            },
        ];
        let weights = digit_curl_weights(digit_idx, num_bones);
        let flex_axis = if digit_idx == 0 {
            Vec3::new(0.28, -0.96 * side_sign, 0.0).normalize()
        } else {
            Vec3::new(0.0, side_sign, 0.0)
        };
        let eval_backoff = |backoff_rad: f32| -> (f32, [Quat; 4]) {
            let mut pos = Vec3::new(
                spec.base_pos_l.x * side_sign,
                spec.base_pos_l.y,
                spec.base_pos_l.z,
            ) * scale;
            let mut accum = Quat::IDENTITY;
            let mut min_clear = f32::INFINITY;
            let mut quats = base_quats;
            for k in 0..num_bones {
                if digit_idx > 0 && num_bones == 4 && k == 0 {
                    // Rigid palm metacarpal (`Finger*0`) sits inside the palm; propagate its
                    // rotation without advancing from the MCP knuckle or colliding with the prop.
                    let q_k = base_quats[0];
                    quats[0] = q_k;
                    accum = (accum * q_k).normalize();
                    continue;
                }
                let delta_q = if backoff_rad > 1e-6 && weights[k] > 1e-4 {
                    Quat::from_axis_angle(flex_axis, -backoff_rad * weights[k])
                } else {
                    Quat::IDENTITY
                };
                let q_k = (base_quats[k] * delta_q).normalize();
                quats[k] = q_k;
                accum = (accum * q_k).normalize();
                let (raw_seg_l, r) = if digit_idx > 0 && num_bones == 4 {
                    match k {
                        1 => (spec.seg_vecs_l[0], spec.phalanx_radii_m[0] * scale),
                        2 => (spec.seg_vecs_l[1], spec.phalanx_radii_m[1] * scale),
                        _ => (
                            spec.seg_vecs_l[2] + spec.seg_vecs_l[3],
                            spec.phalanx_radii_m[2] * scale,
                        ),
                    }
                } else if num_bones == 3 && digit_idx > 0 && k == 2 {
                    (
                        spec.seg_vecs_l[2] + spec.seg_vecs_l[3],
                        spec.phalanx_radii_m[k] * scale,
                    )
                } else {
                    (spec.seg_vecs_l[k], spec.phalanx_radii_m[k] * scale)
                };
                let seg = Vec3::new(raw_seg_l.x * side_sign, raw_seg_l.y, raw_seg_l.z) * scale;
                let next_pos = pos + accum * seg;
                let mid = pos.lerp(next_pos, 0.5);
                let c_mid = sdf.signed_distance(mid) - r;
                let c_end = sdf.signed_distance(next_pos) - r;
                min_clear = min_clear.min(c_mid).min(c_end);
                pos = next_pos;
            }
            (min_clear, quats)
        };

        let allowed_overlap_m = (0.0015 * scale).max(0.0012 * params.pressure * scale);
        let (base_clear, _) = eval_backoff(0.0);
        if base_clear >= -allowed_overlap_m {
            // Artist-authored digit already clears the prop surface (within soft skin-pad tolerance)
            // -> leave 100% untouched!
            continue;
        }
        // Bisect minimum outward uncurl within `[0, 15°]` to resolve surface penetration.
        let mut lo = 0.0_f32;
        let mut hi = max_clamp_rad;
        for _ in 0..8 {
            let mid = 0.5 * (lo + hi);
            let (c, _) = eval_backoff(mid);
            if c >= -allowed_overlap_m {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        let (_, clamped_quats) = eval_backoff(hi);
        clamped_digits += 1;
        max_applied_deg = max_applied_deg.max(hi.to_degrees());
        for k in 0..num_bones {
            if weights[k] <= 1e-4 {
                continue;
            }
            clamped_overrides.push(BonePoseOverride {
                bone_id: bone_ids[k],
                local_translation: None,
                local_rotation: Some(clamped_quats[k].to_array()),
                local_scale: None,
                weight: 1.0,
            });
        }
    }

    (clamped_overrides, clamped_digits, max_applied_deg)
}

/// Returns `Some(HandSide)` if `bone_id` belongs to a canonical left or right finger/thumb chain.
pub fn finger_bone_hand_side(bone_id: u16) -> Option<HandSide> {
    for spec in &DIGIT_SPECS {
        if spec.bone_ids_l.contains(&bone_id) {
            return Some(HandSide::Left);
        }
        if spec.bone_ids_r.contains(&bone_id) {
            return Some(HandSide::Right);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::bones::{
        is_canonical_finger_bone, SKEL_L_FINGER10, SKEL_L_FINGER13, SKEL_L_FINGER20,
        SKEL_R_FINGER00, SKEL_R_FINGER10, SKEL_R_FINGER13, SKEL_R_FINGER20, SKEL_R_FINGER30,
        SKEL_R_FINGER40,
    };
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

    /// Independent forward kinematics of the EMITTED finger pose: rebuild every digit chain from
    /// the `finger_overrides` quaternions and the digit rest geometry, returning hand-surface
    /// spheres `(centre_in_hand, radius)` (knuckles, every phalanx end, palm pad).
    fn fk_emitted_hand_surface(
        out: &SynthesizedGrasp,
        side: HandSide,
        four_phalanx: bool,
        calibrated: Option<&CalibratedHandGeometry>,
    ) -> Vec<(Vec3, f32)> {
        let side_sign = if side == HandSide::Left { 1.0 } else { -1.0 };
        let mirror = |v: Vec3| Vec3::new(v.x * side_sign, v.y, v.z);
        let mut spheres = Vec::new();
        for digit in 0..5 {
            let spec = resolve_digit_spec(digit, calibrated);
            let n = if digit == 0 || !four_phalanx { 3 } else { 4 };
            let ids = if side == HandSide::Left { spec.bone_ids_l } else { spec.bone_ids_r };
            let mut pos = mirror(spec.base_pos_l);
            spheres.push((pos, spec.phalanx_radii_m[0]));
            let mut accum = Quat::IDENTITY;
            for (k, &bone) in ids.iter().enumerate().take(n) {
                let q = out
                    .finger_overrides
                    .iter()
                    .find(|o| o.bone_id == bone)
                    .and_then(|o| o.local_rotation)
                    .map_or(Quat::IDENTITY, Quat::from_array);
                accum = (accum * q).normalize();
                let (seg, r) = match (digit, n, k) {
                    (1..=4, 4, 0) => continue,
                    (1..=4, 4, 1) => (spec.seg_vecs_l[0], spec.phalanx_radii_m[0]),
                    (1..=4, 4, 2) => (spec.seg_vecs_l[1], spec.phalanx_radii_m[1]),
                    (1..=4, _, 2) | (1..=4, 4, 3) => {
                        (spec.seg_vecs_l[2] + spec.seg_vecs_l[3], spec.phalanx_radii_m[2])
                    }
                    _ => (spec.seg_vecs_l[k], spec.phalanx_radii_m[k]),
                };
                pos += accum * mirror(seg);
                spheres.push((pos, r));
            }
        }
        for x in PALM_SEAT_SAMPLE_X_M {
            for y in PALM_SEAT_SAMPLE_Y_M {
                spheres.push((Vec3::new(x * side_sign, y, PALM_VENTRAL_SKIN_Z_M), 0.0));
            }
        }
        spheres
    }

    /// `(base_in_hand, unit axis toward tip, length)` of the held prop.
    fn prop_axis_in_hand(out: &SynthesizedGrasp, prop: &PropGeometry) -> (Vec3, Vec3, f32) {
        let axis = (out.prop_rot_in_hand * Vec3::from_array(prop.principal_axis_local)).normalize();
        let len = prop.length_m;
        (Vec3::from_array(out.prop_centroid_in_hand_m) - axis * (0.5 * len), axis, len)
    }

    /// Leading edge (from the prop base) of the emitted hand pose, measured independently.
    fn emitted_leading_edge_m(
        out: &SynthesizedGrasp,
        req: &GraspRequest,
        calibrated: Option<&CalibratedHandGeometry>,
    ) -> f32 {
        let (base, axis, _) = prop_axis_in_hand(out, &req.prop);
        fk_emitted_hand_surface(out, req.side, req.has_four_phalanx_fingers, calibrated)
            .into_iter()
            .map(|(p, r)| (p - base).dot(axis) + r)
            .fold(f32::NEG_INFINITY, f32::max)
    }

    /// Short thick (mug), long thin (rod) and tapered (bottle: barrel -> shoulder -> neck) props.
    fn extent_test_props() -> [(&'static str, PropGeometry, Vec<f32>); 3] {
        [
            ("short_thick", sample_wide_cylinder_prop(), Vec::new()),
            (
                "long_thin",
                PropGeometry::from_min_max("rod", 1, [-0.012, -0.012, -0.15], [0.012, 0.012, 0.15]),
                Vec::new(),
            ),
            (
                "tapered",
                PropGeometry::from_min_max("bottle", 2, [-0.034, -0.033, 0.0], [0.034, 0.033, 0.218]),
                vec![0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.012, 0.012],
            ),
        ]
    }

    #[test]
    fn hand_extent_matches_emitted_finger_fk_for_both_hands_and_three_prop_shapes() {
        for (name, prop, radii) in extent_test_props() {
            let mut per_side = Vec::new();
            for side in [HandSide::Left, HandSide::Right] {
                let req = GraspRequest {
                    side,
                    archetype: GraspArchetype::CylinderWrap,
                    prop: prop.clone(),
                    hand_scale: 1.0,
                    grip_pressure: 0.78,
                    has_four_phalanx_fingers: true,
                };
                let out = synthesize_grasp_with_station(&req, None, &radii, None, Some(0.42), None);
                let ext = out.hand_extent;
                let len = prop.length_m;

                // 1. The measurement is the forward kinematics of the pose actually emitted.
                let fk_lead = emitted_leading_edge_m(&out, &req, None);
                assert!(
                    (ext.tipward_reach_from_base_m - fk_lead).abs() < 5e-4,
                    "{name} {side:?}: measured leading edge {:.1} mm != emitted-pose FK {:.1} mm",
                    ext.tipward_reach_from_base_m * 1000.0,
                    fk_lead * 1000.0
                );
                assert!((ext.free_tip_length_m - (len - fk_lead)).abs() < 5e-4);
                assert!((ext.prop_length_m - len).abs() < 1e-6);

                // 2. Hand-computed floor: the index MCP knuckle does not move with curl. The
                //    cylinder axis runs along hand `-Y` through the grasp centre at `y = -6 mm`, so
                //    the knuckle (`y = -26 mm`, 8.5 mm soft tissue) sits 28.5 mm tip-ward of the
                //    station, and nothing of the hand can lead by less.
                let station = ext.grip_station_from_base_m.expect("procedural seat has a station");
                assert!((station - 0.42 * len).abs() < 1e-5, "{name}: station {station}");
                assert!(
                    ext.tipward_reach_from_base_m >= station + 0.0285 - 5e-4,
                    "{name} {side:?}: leading edge {:.1} mm is behind the index knuckle {:.1} mm",
                    ext.tipward_reach_from_base_m * 1000.0,
                    (station + 0.0285) * 1000.0
                );
                // ...and the pinky side of the palm reaches base-ward of the station.
                assert!(ext.baseward_reach_from_base_m < station - 0.030);
                assert!(ext.finger_span_from_base_m[0] < ext.finger_span_from_base_m[1]);
                per_side.push(ext);
            }
            // 3. Left and right hands mirror exactly along the prop.
            let (l, r) = (per_side[0], per_side[1]);
            assert!((l.tipward_reach_from_base_m - r.tipward_reach_from_base_m).abs() < 5e-4);
            assert!((l.baseward_reach_from_base_m - r.baseward_reach_from_base_m).abs() < 5e-4);
            assert_eq!(l.leading_part, r.leading_part);
        }
    }

    #[test]
    fn hand_extent_on_the_medicine_bottle_is_led_by_the_thumb_and_leaves_56mm_free() {
        // 218 mm bottle gripped at 0.42 (91.6 mm from the base): the thumb lying along the barrel
        // leads (~162 mm from the base); the index finger edge is ~124 mm.
        let prop =
            PropGeometry::from_min_max("bottle", 2, [-0.034, -0.033, 0.0], [0.034, 0.033, 0.218]);
        let radii = [0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.012, 0.012];
        for side in [HandSide::Left, HandSide::Right] {
            let req = GraspRequest {
                side,
                archetype: GraspArchetype::CylinderWrap,
                prop: prop.clone(),
                hand_scale: 1.0,
                grip_pressure: 0.78,
                has_four_phalanx_fingers: true,
            };
            let out = synthesize_grasp_with_station(&req, None, &radii, None, Some(0.42), None);
            let ext = out.hand_extent;
            assert_eq!(ext.leading_part, 0, "{side:?}: thumb must lead");
            assert!((ext.tipward_reach_from_base_m - 0.162).abs() < 0.004, "{ext:?}");
            assert!((ext.free_tip_length_m - 0.056).abs() < 0.004, "{ext:?}");
            let (base, axis, _) = prop_axis_in_hand(&out, &prop);
            let index_lead = ext
                .samples()
                .filter(|&(_, _, part)| part == 1)
                .map(|(p, r, _)| (p - base).dot(axis) + r)
                .fold(f32::NEG_INFINITY, f32::max);
            assert!((index_lead - 0.124).abs() < 0.004, "index edge {index_lead}");
        }
    }

    fn bottle_prop(len: f32) -> (PropGeometry, Vec<f32>) {
        // Barrel 34 mm -> neck 12 mm over the last ~2/7 of the length.
        (
            PropGeometry::from_min_max("bottle", 2, [-0.034, -0.033, 0.0], [0.034, 0.033, len]),
            vec![0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.012, 0.012],
        )
    }

    /// Assert, from independent FK of the emitted finger pose, that the hand's leading edge stays
    /// `standoff` in front of the entry plane when the tip is at the plan's effective max depth.
    fn assert_hand_clears_entry(
        plan: &InsertionGripPlan,
        req: &GraspRequest,
        label: &str,
    ) -> f32 {
        let lead = emitted_leading_edge_m(&plan.grasp, req, None);
        let len = req.prop.length_m;
        let entry_plane = len - plan.effective_max_depth_m;
        assert!(
            lead + plan.standoff_m <= entry_plane + 5e-4,
            "{label}: leading edge {:.1} mm + standoff {:.1} mm passes the entry plane {:.1} mm \
             (depth {:.1} mm)",
            lead * 1000.0,
            plan.standoff_m * 1000.0,
            entry_plane * 1000.0,
            plan.effective_max_depth_m * 1000.0
        );
        entry_plane - lead
    }

    #[test]
    fn insertion_plan_keeps_the_hand_clear_of_the_entry_plane_for_any_prop_hand_and_depth() {
        let standoff = 0.015;
        // (label, prop length, expect depth clamp at 65 mm)
        let cases = [("bottle_218", 0.218, false), ("rod_300", 0.300, false), ("vial_150", 0.150, true)];
        for (label, len, clamps_deep) in cases {
            let (prop, radii) = if label.starts_with("rod") {
                (
                    PropGeometry::from_min_max("rod", 1, [-0.012, -0.012, 0.0], [0.012, 0.012, len]),
                    Vec::new(),
                )
            } else {
                bottle_prop(len)
            };
            for side in [HandSide::Left, HandSide::Right] {
                let req = GraspRequest {
                    side,
                    archetype: GraspArchetype::CylinderWrap,
                    prop: prop.clone(),
                    hand_scale: 1.0,
                    grip_pressure: 0.78,
                    has_four_phalanx_fingers: true,
                };
                for depth in [0.035_f32, 0.065] {
                    let demand = InsertionClearanceDemand {
                        min_depth_m: 0.0,
                        max_depth_m: depth,
                        standoff_m: standoff,
                    };
                    let plan =
                        plan_grasp_for_insertion(&req, None, &radii, None, Some(0.42), None, demand);
                    let tag = format!("{label} {side:?} depth {depth}");
                    let clearance = assert_hand_clears_entry(&plan, &req, &tag);
                    assert!(plan.effective_max_depth_m <= depth + 1e-6, "{tag}");
                    assert!(plan.effective_max_depth_m >= plan.min_depth_m, "{tag}");
                    // The hand never leaves the prop.
                    assert!(plan.grasp.hand_extent.baseward_reach_from_base_m >= -1e-3, "{tag}");
                    // The station only ever slides base-ward from the authored preference.
                    let station = plan.station_fraction.unwrap();
                    assert!(station <= 0.42 + 1e-5, "{tag}: station {station}");
                    if plan.depth_clamped {
                        assert!(
                            (clearance - plan.standoff_m).abs() < 1e-3,
                            "{tag}: a clamped plan stops exactly at the standoff, got {clearance}"
                        );
                    } else {
                        assert!((plan.effective_max_depth_m - depth).abs() < 1e-6, "{tag}");
                    }
                    if depth > 0.06 {
                        assert_eq!(plan.depth_clamped, clamps_deep, "{tag}: {plan:?}");
                    }
                }
            }
        }

        // A prop the hand covers almost entirely cannot be kept clear at any depth: the depth
        // falls to the contact minimum and the plan says so.
        let (prop, radii) = bottle_prop(0.120);
        let req = GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop,
            hand_scale: 1.0,
            grip_pressure: 0.78,
            has_four_phalanx_fingers: true,
        };
        let demand = InsertionClearanceDemand {
            min_depth_m: 0.005,
            max_depth_m: 0.065,
            standoff_m: standoff,
        };
        let plan = plan_grasp_for_insertion(&req, None, &radii, None, Some(0.42), None, demand);
        assert!(plan.depth_clamped);
        assert!((plan.effective_max_depth_m - 0.005).abs() < 1e-6, "{plan:?}");
        assert!(plan.hand_to_entry_clearance_at_max_depth_m() < plan.standoff_m);
    }

    #[test]
    fn insertion_plan_slides_the_medicine_bottle_grip_base_ward_instead_of_the_hand_at_the_lips() {
        let (prop, radii) = bottle_prop(0.218);
        let demand = InsertionClearanceDemand {
            min_depth_m: 0.0,
            max_depth_m: 0.053,
            standoff_m: 0.015,
        };
        for side in [HandSide::Left, HandSide::Right] {
            let req = GraspRequest {
                side,
                archetype: GraspArchetype::CylinderWrap,
                prop: prop.clone(),
                hand_scale: 1.0,
                grip_pressure: 0.78,
                has_four_phalanx_fingers: true,
            };
            // The authored station alone puts the thumb 3 mm from the lips at the shoulder stop.
            let authored = synthesize_grasp_with_station(&req, None, &radii, None, Some(0.42), None);
            let authored_clear = 0.218 - 0.053 - emitted_leading_edge_m(&authored, &req, None);
            assert!(authored_clear < 0.015, "authored grip already clear: {authored_clear}");

            let plan = plan_grasp_for_insertion(&req, None, &radii, None, Some(0.42), None, demand);
            assert!(plan.station_moved && !plan.depth_clamped, "{plan:?}");
            assert!((plan.effective_max_depth_m - 0.053).abs() < 1e-6);
            let clearance = assert_hand_clears_entry(&plan, &req, &format!("{side:?}"));
            assert!(clearance <= 0.015 + 0.002, "slides no further than needed: {clearance}");
            // The fingers stay on the 34 mm barrel.
            assert!(grip_wrap_is_valid(&plan.grasp, &radii, 1.0));
            assert!(plan.grasp.max_finger_penetration_mm <= 1.0);
        }
    }

    #[test]
    fn insertion_plan_does_not_grip_across_a_taper_step() {
        // Flask with a 12 mm stem at its base (0..43 mm), a flare to the 34 mm barrel at 87 mm and
        // the barrel up to the 260 mm tip. Sliding far enough base-ward to clear 65 mm would put
        // the fingers across the flare, so the station stops at the barrel and depth is clamped.
        let prop =
            PropGeometry::from_min_max("flask", 3, [-0.034, -0.033, 0.0], [0.034, 0.033, 0.26]);
        let radii = [0.012, 0.012, 0.034, 0.034, 0.034, 0.034, 0.034];
        let req = GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop,
            hand_scale: 1.0,
            grip_pressure: 0.78,
            has_four_phalanx_fingers: true,
        };
        let demand = InsertionClearanceDemand {
            min_depth_m: 0.01,
            max_depth_m: 0.065,
            standoff_m: 0.015,
        };
        let plan = plan_grasp_for_insertion(&req, None, &radii, None, Some(0.6), None, demand);
        assert!(grip_wrap_is_valid(&plan.grasp, &radii, 1.0), "{plan:?}");
        assert!(plan.station_moved && plan.depth_clamped, "{plan:?}");
        // The fingers stop short of the flare (>= 80 mm from the base, where r >= 32 mm).
        assert!(plan.grasp.hand_extent.finger_span_from_base_m[0] > 0.075, "{plan:?}");
        assert_hand_clears_entry(&plan, &req, "flask");
    }

    #[test]
    fn insertion_plan_never_moves_an_authored_prop_pose_and_clamps_depth_instead() {
        let (prop, radii) = bottle_prop(0.218);
        let req = GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop,
            hand_scale: 1.0,
            grip_pressure: 0.78,
            has_four_phalanx_fingers: true,
        };
        let seated = synthesize_grasp_with_station(&req, None, &radii, None, Some(0.42), None);
        let pose = (seated.prop_centroid_in_hand_m, seated.prop_rot_in_hand);
        let demand = InsertionClearanceDemand {
            min_depth_m: 0.0,
            max_depth_m: 0.065,
            standoff_m: 0.015,
        };
        let plan =
            plan_grasp_for_insertion(&req, Some(pose), &radii, None, Some(0.42), None, demand);
        assert!(!plan.station_moved && plan.station_fraction.is_none());
        assert_eq!(plan.grasp.prop_centroid_in_hand_m, seated.prop_centroid_in_hand_m);
        assert!(plan.depth_clamped);
        assert_hand_clears_entry(&plan, &req, "explicit pose");
    }

    #[test]
    fn curved_grip_slides_or_limits_depth_without_changing_explicit_poses() {
        for side in [HandSide::Left, HandSide::Right] {
            let (prop, radii) = bottle_prop(0.218);
            let req = GraspRequest {
                side,
                archetype: GraspArchetype::CylinderWrap,
                prop,
                hand_scale: 1.0,
                grip_pressure: 0.78,
                has_four_phalanx_fingers: true,
            };
            let demand = InsertionClearanceDemand {
                min_depth_m: 0.0,
                max_depth_m: 0.04,
                standoff_m: 0.015,
            };
            let plan = |pose, cosine| {
                plan_grasp_for_tangent(&req, pose, &radii, None, Some(0.42), None, demand, cosine)
            };
            let straight = plan_grasp_for_insertion(&req, None, &radii, None, Some(0.42), None, demand);
            assert_eq!(straight, plan(None, 1.0));
            let cosine = 20_f32.to_radians().cos();
            let bent = plan(None, cosine);
            assert!(bent.station_fraction < straight.station_fraction);
            assert!(projected_free_tip_m(&bent.grasp, cosine)
                >= bent.effective_max_depth_m + demand.standoff_m - 1e-4);
            let pose = (straight.grasp.prop_centroid_in_hand_m, straight.grasp.prop_rot_in_hand);
            let fixed = plan(Some(pose), cosine);
            let original = plan(Some(pose), 1.0);
            assert_eq!(fixed.grasp, original.grasp);
            assert!(!fixed.station_moved && fixed.depth_clamped);
            assert!(fixed.effective_max_depth_m < original.effective_max_depth_m);
        }
    }

    #[test]
    fn hand_extent_follows_calibrated_hand_geometry() {
        // A calibrated hand with a 20% longer thumb reaches further along the prop.
        let prop =
            PropGeometry::from_min_max("bottle", 2, [-0.034, -0.033, 0.0], [0.034, 0.033, 0.218]);
        let radii = [0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.012, 0.012];
        let req = GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop,
            hand_scale: 1.0,
            grip_pressure: 0.78,
            has_four_phalanx_fingers: true,
        };
        let digit = |d: usize| {
            let spec = DIGIT_SPECS[d];
            let grow = if d == 0 { 1.2 } else { 1.0 };
            CalibratedDigitRest {
                base_pos_l: spec.base_pos_l.to_array(),
                seg_vecs_l: spec.seg_vecs_l.map(|s| (s * grow).to_array()),
                rest_splay_deg: spec.rest_splay_deg,
            }
        };
        let cal = CalibratedHandGeometry {
            digits: [digit(0), digit(1), digit(2), digit(3), digit(4)],
            ph_socket_local_m: None,
            ph_socket_rot_in_hand: None,
        };
        let plain = synthesize_grasp_with_station(&req, None, &radii, None, Some(0.42), None);
        let longer = synthesize_grasp_with_station(&req, None, &radii, Some(&cal), Some(0.42), None);
        let fk = emitted_leading_edge_m(&longer, &req, Some(&cal));
        assert!((longer.hand_extent.tipward_reach_from_base_m - fk).abs() < 5e-4);
        assert!(
            longer.hand_extent.tipward_reach_from_base_m
                > plain.hand_extent.tipward_reach_from_base_m + 0.005,
            "calibrated longer thumb must lead further: {} vs {}",
            longer.hand_extent.tipward_reach_from_base_m,
            plain.hand_extent.tipward_reach_from_base_m
        );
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

    #[test]
    fn four_bone_metacarpals_stay_rigid_thumb_natural_and_explicit_pose_wraps_cleanly() {
        let bottle = PropGeometry::from_min_max(
            "tonic_bottle",
            0x8D9A_D9F0,
            [-0.034, -0.033, -0.109],
            [0.034, 0.033, 0.109],
        );
        for side in [HandSide::Left, HandSide::Right] {
            let out = synthesize_grasp(&GraspRequest {
                side,
                archetype: GraspArchetype::CylinderWrap,
                prop: bottle.clone(),
                hand_scale: 1.0,
                grip_pressure: 0.78,
                has_four_phalanx_fingers: true,
            });
            assert!(out.active_curled_finger_bones >= 12);
            assert!(out.max_finger_penetration_mm <= 1.0);

            let angle_deg = |id: u16| -> f32 {
                let q = out
                    .finger_overrides
                    .iter()
                    .find(|o| o.bone_id == id)
                    .and_then(|o| o.local_rotation)
                    .map(Quat::from_array)
                    .unwrap_or(Quat::IDENTITY);
                q.angle_between(Quat::IDENTITY).to_degrees()
            };
            let (idx0, mid0) = if side == HandSide::Left {
                (SKEL_L_FINGER10, SKEL_L_FINGER20)
            } else {
                (SKEL_R_FINGER10, SKEL_R_FINGER20)
            };
            assert!(
                angle_deg(idx0) < 1.0 && angle_deg(mid0) < 1.0,
                "{side:?}: index/middle metacarpals must stay rigid (< 1 deg), got idx={:.2}, mid={:.2}",
                angle_deg(idx0),
                angle_deg(mid0)
            );
        }

        // Verify right-hand ring/pinky metacarpal arch, natural thumb CMC (< 65 deg), and explicit pose SDF wrap.
        let rot_q = Quat::from_euler(
            glam::EulerRot::XYZ,
            90.0_f32.to_radians(),
            -15.0_f32.to_radians(),
            -180.0_f32.to_radians(),
        )
        .normalize();
        let explicit = synthesize_grasp_at_pose(
            &GraspRequest {
                side: HandSide::Right,
                archetype: GraspArchetype::CylinderWrap,
                prop: bottle,
                hand_scale: 1.0,
                grip_pressure: 0.78,
                has_four_phalanx_fingers: true,
            },
            Some(([-0.0877, -0.0523, -0.0360], rot_q)),
        );
        let q_ang = |id: u16| -> f32 {
            explicit
                .finger_overrides
                .iter()
                .find(|o| o.bone_id == id)
                .and_then(|o| o.local_rotation)
                .map(Quat::from_array)
                .unwrap_or(Quat::IDENTITY)
                .angle_between(Quat::IDENTITY)
                .to_degrees()
        };
        assert!(q_ang(SKEL_R_FINGER10) < 1.0);
        assert!(q_ang(SKEL_R_FINGER20) < 1.0);
        assert!(q_ang(SKEL_R_FINGER30) <= 12.0);
        assert!(q_ang(SKEL_R_FINGER40) <= 12.0);
        assert!(
            q_ang(SKEL_R_FINGER00) < 75.0,
            "thumb CMC must stay within anatomical opposition (< 75 deg), got {:.1}",
            q_ang(SKEL_R_FINGER00)
        );
        assert!(explicit.active_curled_finger_bones >= 12);
        assert!(
            explicit.max_finger_penetration_mm <= 1.0,
            "explicit pose grasp penetrated {:.2} mm",
            explicit.max_finger_penetration_mm
        );
    }

    #[test]
    fn tapered_sdf_handles_empty_single_and_multi_station_profiles_with_endcaps() {
        let base_sdf = HandLocalPropSdf {
            archetype: GraspArchetype::CylinderWrap,
            centroid_in_hand: Vec3::ZERO,
            rot_in_hand: Quat::IDENTITY,
            principal_axis_local: Vec3::Z,
            half_extents: Vec3::new(0.034, 0.034, 0.109),
            radius_m: 0.034,
            length_m: 0.218,
            segment_radii_base_to_tip_m: Vec::new(),
        };
        // Empty -> uniform 0.034 m radius across axial span.
        assert!((base_sdf.signed_distance(Vec3::new(0.040, 0.0, -0.09)) - 0.006).abs() < 1e-5);
        assert!((base_sdf.signed_distance(Vec3::new(0.040, 0.0, 0.09)) - 0.006).abs() < 1e-5);

        // Single element -> constant overridden radius 0.018 m.
        let mut one_sdf = base_sdf.clone();
        one_sdf.segment_radii_base_to_tip_m = vec![0.018];
        assert!((one_sdf.signed_distance(Vec3::new(0.030, 0.0, 0.0)) - 0.012).abs() < 1e-5);
        assert!((one_sdf.signed_distance(Vec3::new(0.030, 0.0, 0.10)) - 0.012).abs() < 1e-5);

        // Multi-station tapered medicine bottle: [0.034, 0.034, 0.014, 0.010] over length 0.218 m.
        let mut tapered_sdf = base_sdf;
        tapered_sdf.segment_radii_base_to_tip_m = vec![0.034, 0.034, 0.014, 0.010];
        let z_base = -0.109;
        let z_s1 = -0.109 + 0.218 / 3.0;
        let z_s2 = -0.109 + 2.0 * 0.218 / 3.0;
        let z_tip = 0.109;

        assert!((tapered_sdf.signed_distance(Vec3::new(0.044, 0.0, z_base)) - 0.010).abs() < 1e-5);
        assert!((tapered_sdf.signed_distance(Vec3::new(0.044, 0.0, z_s1)) - 0.010).abs() < 1e-5);
        assert!((tapered_sdf.signed_distance(Vec3::new(0.024, 0.0, z_s2)) - 0.010).abs() < 1e-5);
        assert!((tapered_sdf.signed_distance(Vec3::new(0.020, 0.0, z_tip)) - 0.010).abs() < 1e-5);
        // Midpoint between s1 (r=0.034) and s2 (r=0.014) is z=0.0, r=0.024.
        assert!((tapered_sdf.signed_distance(Vec3::new(0.034, 0.0, 0.0)) - 0.010).abs() < 1e-5);
        // Past tip endcap (z = 0.119, 10 mm beyond tip, radial x = 0.015 > tip radius 0.010):
        // outside endcap disk distance = hypot(0.005, 0.010).
        let expected_cap = 0.005_f32.hypot(0.010);
        assert!((tapered_sdf.signed_distance(Vec3::new(0.015, 0.0, z_tip + 0.010)) - expected_cap).abs() < 1e-5);
    }

    #[test]
    fn tapered_medicine_bottle_produces_tighter_index_and_middle_wrap_with_zero_penetration() {
        let medicine_bottle = PropGeometry::from_min_max(
            "medicine_bottle",
            0x5555_6666,
            [-0.034, -0.034, -0.109],
            [0.034, 0.034, 0.109],
        );
        assert!((medicine_bottle.radius_m - 0.034).abs() < 1e-5);
        assert!((medicine_bottle.length_m - 0.218).abs() < 1e-5);
        let taper = [0.034_f32, 0.034, 0.014, 0.010];

        for side in [HandSide::Left, HandSide::Right] {
            for archetype in [GraspArchetype::CylinderWrap, GraspArchetype::PinchNeck] {
                let req = GraspRequest {
                    side,
                    archetype,
                    prop: medicine_bottle.clone(),
                    hand_scale: 1.0,
                    grip_pressure: 0.78,
                    has_four_phalanx_fingers: true,
                };
                let uniform = synthesize_grasp_calibrated(&req, None, &[], None);
                let tapered = synthesize_grasp_calibrated(&req, None, &taper, None);

                assert!(
                    tapered.max_finger_penetration_mm <= 1.0,
                    "{side:?} {archetype:?}: tapered penetration {:.3} mm exceeded 1.0 mm",
                    tapered.max_finger_penetration_mm
                );
                assert!(
                    tapered.finger_curls_deg[1] > uniform.finger_curls_deg[1] + 5.0,
                    "{side:?} {archetype:?}: index finger must wrap tighter on tapered neck/shoulder: tapered={:.2}, uniform={:.2}",
                    tapered.finger_curls_deg[1],
                    uniform.finger_curls_deg[1]
                );
                assert!(
                    tapered.finger_curls_deg[2] > uniform.finger_curls_deg[2] + 5.0,
                    "{side:?} {archetype:?}: middle finger must wrap tighter on tapered neck/shoulder: tapered={:.2}, uniform={:.2}",
                    tapered.finger_curls_deg[2],
                    uniform.finger_curls_deg[2]
                );

                // Palm-seated prop pose must pull prop closer into palm/thumb-web (`+Z` less negative)
                // than floating on the 34 mm max bounding-box radius.
                let (uniform_off, _) = compute_palm_seated_prop_pose(&req, &[], None);
                let (tapered_off, _) = compute_palm_seated_prop_pose(&req, &taper, None);
                assert!(
                    tapered_off[2] > uniform_off[2] + 0.004,
                    "{side:?} {archetype:?}: palm-seated offset must seat closer to palm/web: tapered_z={:.4}, uniform_z={:.4}",
                    tapered_off[2],
                    uniform_off[2]
                );
            }
        }
    }

    #[test]
    fn calibrated_hand_geometry_overrides_digit_specs_and_shifts_phalanx_clearance() {
        let prop = sample_cylinder_prop();
        let req = GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop,
            hand_scale: 1.0,
            grip_pressure: 0.75,
            has_four_phalanx_fingers: true,
        };

        let canonical_cal = CalibratedHandGeometry {
            digits: std::array::from_fn(|i| CalibratedDigitRest {
                base_pos_l: DIGIT_SPECS[i].base_pos_l.to_array(),
                seg_vecs_l: DIGIT_SPECS[i].seg_vecs_l.map(|v| v.to_array()),
                rest_splay_deg: DIGIT_SPECS[i].rest_splay_deg,
            }),
            ph_socket_local_m: None,
            ph_socket_rot_in_hand: None,
        };

        // Baseline calibrated == DIGIT_SPECS matches `synthesize_grasp_at_pose` bit-for-bit.
        let baseline = synthesize_grasp_at_pose(&req, None);
        let from_canon_cal = synthesize_grasp_calibrated(&req, None, &[], Some(&canonical_cal));
        assert_eq!(baseline, from_canon_cal);

        // Shift finger base/segments (MCP knuckles dorsally +15 mm) and override PH_R_Hand socket
        // under an explicit hand-space prop pose so phalanx clearance shifts cleanly against the SDF.
        let explicit_pose = Some(([-0.064, -0.008, -0.042], Quat::from_rotation_x(90.0_f32.to_radians())));
        let explicit_default = synthesize_grasp_calibrated(&req, explicit_pose, &[], None);

        // 1) Shift MCP knuckles +15 mm dorsally (+Z): fingers start further away and must curl deeper.
        let mut dorsal_cal = canonical_cal.clone();
        for d in dorsal_cal.digits.iter_mut().skip(1) {
            d.base_pos_l[2] += 0.015;
        }
        dorsal_cal.digits[1].rest_splay_deg = -14.0;
        dorsal_cal.ph_socket_local_m = Some([-0.062, -0.015, -0.040]);

        let explicit_dorsal = synthesize_grasp_calibrated(&req, explicit_pose, &[], Some(&dorsal_cal));
        assert!(explicit_dorsal.max_finger_penetration_mm <= 1.0);
        assert!(
            (explicit_dorsal.finger_curls_deg[1] - explicit_default.finger_curls_deg[1]).abs() > 10.0,
            "calibrated MCP shift must visibly shift synthesized index curl: default={:.2}, cal={:.2}",
            explicit_default.finger_curls_deg[1],
            explicit_dorsal.finger_curls_deg[1]
        );
        assert!(
            (explicit_dorsal.finger_curls_deg[2] - explicit_default.finger_curls_deg[2]).abs() > 10.0,
            "calibrated MCP shift must visibly shift synthesized middle curl: default={:.2}, cal={:.2}",
            explicit_default.finger_curls_deg[2],
            explicit_dorsal.finger_curls_deg[2]
        );
        // Overridden rest_splay_deg (-14 vs -5) visibly changes index base joint orientation.
        let idx_base_rot = |g: &SynthesizedGrasp| -> Quat {
            g.finger_overrides
                .iter()
                .find(|o| o.bone_id == SKEL_R_FINGER11)
                .and_then(|o| o.local_rotation)
                .map(Quat::from_array)
                .unwrap()
        };
        let splay_delta_deg = idx_base_rot(&explicit_dorsal)
            .angle_between(idx_base_rot(&explicit_default))
            .to_degrees();
        assert!(
            splay_delta_deg > 5.0,
            "calibrated rest_splay_deg must shift index MCP rotation, delta={splay_delta_deg:.2} deg"
        );
        // Socket offset must shift by exact delta of `ph_socket_local_m`!
        let sock_shift = (Vec3::from_array(explicit_dorsal.prop_offset_in_socket_m)
            - Vec3::from_array(explicit_default.prop_offset_in_socket_m))
        .length();
        assert!(
            sock_shift > 0.010,
            "calibrated ph_socket_local_m must shift prop_offset_in_socket_m, got {sock_shift:.4} m"
        );

        // 2) Lengthen finger phalanges by +25%: longer digits alter clearance contact point cleanly.
        let mut long_cal = canonical_cal;
        for d in long_cal.digits.iter_mut().skip(1) {
            for seg in &mut d.seg_vecs_l {
                seg[0] *= 1.25;
            }
        }
        let explicit_long = synthesize_grasp_calibrated(&req, explicit_pose, &[], Some(&long_cal));
        assert!(explicit_long.max_finger_penetration_mm <= 1.0);
        assert!(
            (explicit_long.finger_curls_deg[1] - explicit_default.finger_curls_deg[1]).abs() > 10.0,
            "longer calibrated phalanges must shift index curl: default={:.2}, long={:.2}",
            explicit_default.finger_curls_deg[1],
            explicit_long.finger_curls_deg[1]
        );
        assert!(
            (explicit_long.finger_curls_deg[2] - explicit_default.finger_curls_deg[2]).abs() > 10.0,
            "longer calibrated phalanges must shift middle curl: default={:.2}, long={:.2}",
            explicit_default.finger_curls_deg[2],
            explicit_long.finger_curls_deg[2]
        );
    }

    /// The medicine flask as the live game reports it (`GET_MODEL_DIMENSIONS`), at the tonic-care
    /// pack's attach pose, which was authored for a bottle of two thirds the width.
    fn live_flask_request(side: HandSide) -> (GraspRequest, [f32; 3], Quat, [f32; 8]) {
        let side_sign = if side == HandSide::Left { 1.0 } else { -1.0 };
        let req = GraspRequest {
            side,
            archetype: GraspArchetype::CylinderWrap,
            prop: PropGeometry::from_min_max("", 0, [-0.034, -0.033, 0.0], [0.034, 0.033, 0.218]),
            hand_scale: 1.0,
            grip_pressure: 0.78,
            has_four_phalanx_fingers: true,
        };
        // Authored for the right hand; the left hand mirrors `x -> -x`.
        let q_r = Quat::from_euler(
            glam::EulerRot::XYZ,
            90.0_f32.to_radians(),
            (-15.0_f32).to_radians(),
            (-180.0_f32).to_radians(),
        );
        let q = if side == HandSide::Right {
            q_r
        } else {
            Quat::from_xyzw(q_r.x, -q_r.y, -q_r.z, q_r.w)
        };
        let centroid = [side_sign * 0.0877, -0.0523, -0.0360];
        // Full-width body for the first five sevenths of the length, then the neck.
        let radii = [0.0335, 0.0335, 0.0335, 0.0335, 0.0335, 0.0335, 0.0152, 0.0152];
        (req, centroid, q, radii)
    }

    fn flask_sdf(req: &GraspRequest, centroid: [f32; 3], q: Quat, radii: &[f32]) -> HandLocalPropSdf {
        let params = sanitize_grasp_params(req);
        HandLocalPropSdf {
            archetype: req.archetype,
            centroid_in_hand: Vec3::from_array(centroid),
            rot_in_hand: q,
            principal_axis_local: params.principal_axis_local,
            half_extents: params.half_extents,
            radius_m: params.radius_m,
            length_m: params.length_m,
            segment_radii_base_to_tip_m: radii.to_vec(),
        }
    }

    /// Smallest skin-to-surface gap along the solved thumb, replayed from the emitted overrides.
    fn solved_thumb_clearance_m(grasp: &SynthesizedGrasp, side_sign: f32, sdf: &HandLocalPropSdf) -> f32 {
        let spec = DIGIT_SPECS[0];
        let mut pos = Vec3::new(spec.base_pos_l.x * side_sign, spec.base_pos_l.y, spec.base_pos_l.z);
        let mut accum = Quat::IDENTITY;
        let mut clearance = f32::INFINITY;
        for k in 0..3 {
            let q = Quat::from_array(grasp.finger_overrides[k].local_rotation.unwrap());
            accum = (accum * q).normalize();
            let seg = spec.seg_vecs_l[k];
            let next = pos + accum * Vec3::new(seg.x * side_sign, seg.y, seg.z);
            let r = spec.phalanx_radii_m[k];
            clearance = clearance
                .min(sdf.signed_distance(0.5 * (pos + next)) - r)
                .min(sdf.signed_distance(next) - r);
            pos = next;
        }
        clearance
    }

    /// The flask pose after the solver has seated it against the palm.
    fn seated(centroid: [f32; 3], grasp: &SynthesizedGrasp) -> [f32; 3] {
        (Vec3::from_array(centroid) + Vec3::from_array(grasp.palm_seat_shift_in_hand_m)).to_array()
    }

    #[test]
    fn explicit_pose_is_pushed_out_of_the_palm_by_the_measured_prop_width() {
        let (req, centroid, q, radii) = live_flask_request(HandSide::Right);
        let grasp = synthesize_grasp_calibrated(&req, Some((centroid, q)), &radii, None);
        let shift = grasp.palm_seat_shift_in_hand_m;
        // 33.5 mm of flask against a pose authored for 22 mm: about 12-13 mm, straight out.
        assert_eq!((shift[0], shift[1]), (0.0, 0.0));
        assert!((-0.0145..=-0.0110).contains(&shift[2]), "seat shift {shift:?}");

        // The palm skin now rests on the flask instead of inside it.
        let sdf = flask_sdf(&req, seated(centroid, &grasp), q, &radii);
        let palm_gap = PALM_SEAT_SAMPLE_X_M
            .iter()
            .flat_map(|&x| PALM_SEAT_SAMPLE_Y_M.iter().map(move |&y| (x, y)))
            .map(|(x, y)| sdf.signed_distance(Vec3::new(-x, y, PALM_VENTRAL_SKIN_Z_M)))
            .fold(f32::INFINITY, f32::min);
        assert!((-0.0012..=0.0005).contains(&palm_gap), "palm gap {palm_gap}");

        // The tip the corridor aims with moves with the prop.
        let unseated_tip = Vec3::from_array(centroid) + (q * Vec3::Z) * 0.109;
        let tip = Vec3::from_array(grasp.prop_tip_offset_in_hand_m);
        assert!((tip - unseated_tip - Vec3::from_array(shift)).length() < 1e-5);

        // A prop the pose already fits is not moved, in either direction.
        let slim = GraspRequest {
            prop: PropGeometry::from_min_max("", 0, [-0.012, -0.012, 0.0], [0.012, 0.012, 0.218]),
            ..req.clone()
        };
        let slim_grasp = synthesize_grasp_calibrated(&slim, Some((centroid, q)), &[], None);
        assert_eq!(slim_grasp.palm_seat_shift_in_hand_m, [0.0; 3]);

        // A pose that runs the prop through the hand is taken as deliberate.
        let through = [-0.054, 0.0, 0.03];
        let pierced = synthesize_grasp_calibrated(&req, Some((through, Quat::IDENTITY)), &radii, None);
        assert_eq!(pierced.palm_seat_shift_in_hand_m, [0.0; 3]);

        // No explicit pose: the procedural seat is already against the palm.
        assert_eq!(
            synthesize_grasp_calibrated(&req, None, &radii, None).palm_seat_shift_in_hand_m,
            [0.0; 3]
        );
    }

    #[test]
    fn thumb_reaims_its_opposition_to_close_on_a_prop_its_flexion_cannot_reach() {
        let (req, centroid, q, radii) = live_flask_request(HandSide::Right);
        let grasp = synthesize_grasp_calibrated(&req, Some((centroid, q)), &radii, None);
        let sdf = flask_sdf(&req, seated(centroid, &grasp), q, &radii);

        // At the archetype prior the thumb hangs beside the flask: flexing it only slides it
        // along the flask's length, so it stays clear at every curl.
        let spec = resolve_digit_spec(0, None);
        let prior = build_digit_synergy_prior(
            0,
            &spec,
            req.archetype,
            -1.0,
            0.78,
            0.0335,
            1.0,
            0.0,
        );
        for curl_deg in [4.0_f32, 30.0, 62.0, 95.0] {
            let (clearance, _) = eval_digit_fk_clearance(
                0,
                &spec,
                -1.0,
                1.0,
                3,
                &prior,
                curl_deg.to_radians(),
                &sdf,
                true,
            );
            assert!(
                clearance > 0.003,
                "prior thumb should miss the flask at {curl_deg} deg, clearance {clearance}"
            );
        }

        let clearance = solved_thumb_clearance_m(&grasp, -1.0, &sdf);
        assert!(
            (-0.0005..=0.0015).contains(&clearance),
            "thumb should rest on the flask surface, clearance {clearance}"
        );
        assert!(grasp.max_finger_penetration_mm <= 1.0);
        // It closes by flexing, not by hyperextending away from an over-rotated base.
        assert!(
            (20.0..=95.0).contains(&grasp.finger_curls_deg[0]),
            "thumb curl {}",
            grasp.finger_curls_deg[0]
        );
        // The fingers still wrap the seated flask.
        for (digit, curl) in grasp.finger_curls_deg.iter().enumerate().skip(1) {
            assert!(*curl > 60.0, "digit {digit} curl {curl}");
        }
    }

    #[test]
    fn thumb_opposition_search_mirrors_between_hands() {
        let (req_r, centroid_r, q_r, radii) = live_flask_request(HandSide::Right);
        let (req_l, centroid_l, q_l, _) = live_flask_request(HandSide::Left);
        let right = synthesize_grasp_calibrated(&req_r, Some((centroid_r, q_r)), &radii, None);
        let left = synthesize_grasp_calibrated(&req_l, Some((centroid_l, q_l)), &radii, None);
        for digit in 0..5 {
            assert!(
                (right.finger_curls_deg[digit] - left.finger_curls_deg[digit]).abs() < 0.05,
                "digit {digit}: right {} left {}",
                right.finger_curls_deg[digit],
                left.finger_curls_deg[digit]
            );
        }
        assert_eq!(
            left.palm_seat_shift_in_hand_m,
            right.palm_seat_shift_in_hand_m,
            "the seat is along the palm normal, which the mirror leaves alone"
        );
        let sdf_l = flask_sdf(&req_l, seated(centroid_l, &left), q_l, &radii);
        let clearance = solved_thumb_clearance_m(&left, 1.0, &sdf_l);
        assert!((-0.0005..=0.0015).contains(&clearance), "left thumb clearance {clearance}");
    }

    #[test]
    fn thumb_keeps_its_prior_when_the_prop_is_out_of_reach() {
        // A small prop pinned beyond the fingertips: no opposition angle reaches it.
        let req = GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop: PropGeometry::from_min_max("", 0, [-0.008, -0.008, -0.015], [0.008, 0.008, 0.015]),
            hand_scale: 1.0,
            grip_pressure: 0.78,
            has_four_phalanx_fingers: true,
        };
        let far = Some(([-0.20, 0.03, 0.02], Quat::IDENTITY));
        let grasp = synthesize_grasp_calibrated(&req, far, &[], None);
        let fallback_deg = 48.0 + 18.0 * 0.78;
        assert!(
            (grasp.finger_curls_deg[0] - fallback_deg).abs() < 0.05,
            "thumb curl {}",
            grasp.finger_curls_deg[0]
        );

        let spec = resolve_digit_spec(0, None);
        let prior = build_digit_synergy_prior(0, &spec, req.archetype, -1.0, 0.78, 0.008, 1.0, 0.0);
        let sdf = flask_sdf(&req, [-0.20, 0.03, 0.02], Quat::IDENTITY, &[]);
        let (_, expected) = eval_digit_fk_clearance(
            0,
            &spec,
            -1.0,
            1.0,
            3,
            &prior,
            fallback_deg.to_radians(),
            &sdf,
            true,
        );
        for (k, q) in expected.iter().take(3).enumerate() {
            let got = Quat::from_array(grasp.finger_overrides[k].local_rotation.unwrap());
            assert!(got.angle_between(*q).to_degrees() < 0.05, "thumb bone {k}");
        }
    }

    #[test]
    fn progressive_distal_wrap_hugs_wide_flask_without_penetration() {
        // Real retail `p_bottlemedicine01x` (68 x 66 x 218 mm) held in right hand with explicit
        // `tonic-care` attach offset: progressive PIP/DIP wrap must curl distal phalanges cleanly
        // around the barrel/shoulder without exceeding 1 mm penetration.
        let req = GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop: PropGeometry::from_min_max(
                "p_bottlemedicine01x",
                0,
                [-0.034, -0.033, -0.109],
                [0.034, 0.033, 0.109],
            ),
            hand_scale: 1.0,
            grip_pressure: 0.78,
            has_four_phalanx_fingers: true,
        };
        let radii = [0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.0155, 0.0155];
        let rot = Quat::from_euler(
            glam::EulerRot::XYZ,
            90.0_f32.to_radians(),
            (-15.0_f32).to_radians(),
            (-180.0_f32).to_radians(),
        );
        let grasp = synthesize_grasp_calibrated(
            &req,
            Some(([-0.0877, -0.0523, -0.0360], rot)),
            &radii,
            None,
        );
        assert!(
            grasp.max_finger_penetration_mm <= 1.0,
            "progressive wrap must preserve <= 1 mm penetration, got {:.3} mm",
            grasp.max_finger_penetration_mm
        );
        assert!(
            grasp.active_curled_finger_bones >= 12,
            "expected >= 12 actively curled finger bones around wide flask, got {}",
            grasp.active_curled_finger_bones
        );
    }

    #[test]
    fn relaxed_hand_baseline_emits_ulnar_graded_natural_curl() {
        let right_4 = synthesize_relaxed_hand_overrides(HandSide::Right, true);
        let left_3 = synthesize_relaxed_hand_overrides(HandSide::Left, false);
        assert_eq!(right_4.len(), 19);
        assert_eq!(left_3.len(), 15);
        for ov in &right_4 {
            assert_eq!(finger_bone_hand_side(ov.bone_id), Some(HandSide::Right));
            let q = Quat::from_array(ov.local_rotation.unwrap());
            assert!(q.is_finite() && (q.length() - 1.0).abs() < 1e-4);
        }
        // Index PIP (`Finger12`, idx 5) should flex less than pinky PIP (`Finger42`, idx 17).
        let idx_pip = Quat::from_array(right_4[5].local_rotation.unwrap())
            .angle_between(Quat::IDENTITY)
            .to_degrees();
        let pinky_pip = Quat::from_array(right_4[17].local_rotation.unwrap())
            .angle_between(Quat::IDENTITY)
            .to_degrees();
        assert!(
            pinky_pip > idx_pip + 4.0 && idx_pip > 4.0 && pinky_pip < 45.0,
            "expected gentle ulnar cascade (index PIP={idx_pip:.1} deg, pinky PIP={pinky_pip:.1} deg)"
        );
    }

    #[test]
    fn calibrated_rdr2_ph_r_hand_places_medicine_bottle_grip_within_5mm() {
        let ph_r = Vec3::new(-0.075, 0.0, 0.0);
        let calibrated = CalibratedHandGeometry {
            digits: std::array::from_fn(|i| CalibratedDigitRest {
                base_pos_l: DIGIT_SPECS[i].base_pos_l.to_array(),
                seg_vecs_l: DIGIT_SPECS[i].seg_vecs_l.map(|v| v.to_array()),
                rest_splay_deg: DIGIT_SPECS[i].rest_splay_deg,
            }),
            ph_socket_local_m: Some(ph_r.to_array()),
            ph_socket_rot_in_hand: None,
        };
        let bottle = PropGeometry::from_min_max(
            "p_bottlemedicine01x",
            1,
            [-0.034, -0.033, 0.0],
            [0.034, 0.033, 0.218],
        );
        let radii = [0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.012, 0.012];
        let req = GraspRequest {
            side: HandSide::Right,
            archetype: GraspArchetype::CylinderWrap,
            prop: bottle.clone(),
            hand_scale: 1.0,
            grip_pressure: 0.78,
            has_four_phalanx_fingers: true,
        };
        let out = synthesize_grasp_with_station(
            &req,
            None,
            &radii,
            Some(&calibrated),
            Some(0.42),
            None,
        );
        let prop_origin_in_hand = ph_r + Vec3::from_array(out.prop_offset_in_socket_m);
        let prop_centroid_in_hand = prop_origin_in_hand
            + out.prop_rot_in_socket * Vec3::from_array(bottle.pivot_offset_local);
        let axis =
            (out.prop_rot_in_socket * Vec3::from_array(bottle.principal_axis_local)).normalize();
        let delta = ph_r - prop_centroid_in_hand;
        let perp_axis_dist_m = (delta - axis * delta.dot(axis)).length();
        let grip_radius_m = 0.034_f32;
        let prop_grip_to_ph_hand_error_mm = (perp_axis_dist_m - grip_radius_m).max(0.0) * 1000.0;
        assert!(
            prop_grip_to_ph_hand_error_mm < 5.0,
            "RDR2 PH_R_Hand (-0.075m) must seat bottle grip axis within 5 mm of grip_radius (perp={perp_axis_dist_m:.4} m, err={prop_grip_to_ph_hand_error_mm:.2} mm)"
        );
        assert!(
            out.max_finger_penetration_mm <= 1.0,
            "calibrated grasp must keep zero finger penetration, got {:.2} mm",
            out.max_finger_penetration_mm
        );
    }
}
