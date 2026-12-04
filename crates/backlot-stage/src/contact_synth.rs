//! Unified multi-part surface contact synthesizer supporting all [`ContactArchetype`] variants:
//! - [`ContactArchetype::HandBodyWrap`]: 15-phalanx five-finger curved-surface wrap via
//!   [`crate::subtle_contact::solve_five_finger_surface_wrap_into`] + palm/finger contact intents.
//! - [`ContactArchetype::LimbCapsuleWrap`]: analytic/constrained upper+lower limb wrap around
//!   partner torso, hip, or limb capsules (`limb_radius + target_radius - squish_m`) with zero
//!   capsule interpenetration.
//! - [`ContactArchetype::SurfacePress`] & [`ContactArchetype::SurfaceSlide`]: normal indentation
//!   + stateful LuGre tangential traction emitting bounded [`SurfaceContactIntent`] primitives
//!     for Tier 2 `Indent` (`SurfaceIndent`) and `SurfaceDrag`.
//! - [`ContactArchetype::OrificeSeal`]: elliptical perimeter compliance aligning hand/mouth/pelvis
//!   seals cleanly against target opening normals.
//!
//! All emitted [`BonePoseOverride`] entries strictly preserve `local_scale: None`, use zero
//! engine-specific bone hashes, execute deterministically, and run well inside `< 0.15 ms`.

use backlot_bridge::{
    bones::{
        SKEL_HEAD, SKEL_L_HAND, SKEL_PELVIS, SKEL_R_HAND, SKEL_SPINE3,
    },
    default_biped_bones, limb_chain_bone_ids, BonePoseOverride, LimbSlot, SkeletonMetrics,
    TransformPod, BIPED_V1_PARENTS,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    body_proxy::{
        capsule_vs_capsule, capsule_vs_ellipsoid, ActorBodyVolume, OrientedCapsule,
        VolumePairContact,
    },
    deform_field::{
        deform_region_mask_for_part, ActorDeformBuffer, DeformFieldPod, DeformPrimitiveKind,
        DeformTierCoverage, DEFORM_FLAG_VOLUME_PRESERVE, DEFORM_REGION_ALL,
        MAX_VERTEX_DISPLACEMENT_M,
    },
    garment::GarmentState,
    ik::solve_two_bone_ik,
    manifest::ContactArchetype,
    subtle_contact::{
        garment_surface_modifiers, solve_five_finger_surface_wrap_into, HandSide,
        LuGreFrictionConfig, LuGreFrictionState, SurfaceWrapTarget,
    },
};

/// Minimum spatial contact radius (meters) emitted on [`SurfaceContactIntent`].
pub const MIN_SURFACE_CONTACT_RADIUS_M: f32 = 0.008;
/// Maximum spatial contact radius (meters) emitted on [`SurfaceContactIntent`].
pub const MAX_SURFACE_CONTACT_RADIUS_M: f32 = 0.25;
/// Default maximum soft-tissue squish depth (meters) when unspecified.
pub const DEFAULT_MAX_SQUISH_M: f32 = 0.012;

/// Bounded surface deformation and tactile contact intent produced by [`synthesize_body_contact`],
/// translating directly into Tier 2 GPU/CPU [`DeformPrimitiveKind::Indent`] and
/// [`DeformPrimitiveKind::SurfaceDrag`] primitives.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfaceContactIntent {
    /// World-space contact site projected onto the target surface.
    pub point_world: [f32; 3],
    /// Unit outward surface normal on the target surface (pointing toward the contacting effector).
    pub normal_world: [f32; 3],
    /// Normal indentation depth in meters (`0.0..=MAX_VERTEX_DISPLACEMENT_M`).
    pub indent_depth_m: f32,
    /// Tangential skin drag displacement vector in meters (orthogonal to `normal_world`).
    pub tangential_drag_m: [f32; 3],
    /// Spatial falloff radius of the contact patch in meters (`0.008..=0.25`).
    pub contact_radius_m: f32,
    /// Target deformation region bitmask (`DEFORM_REGION_*`).
    pub region_mask: u32,
    /// Normalized contact pressure (`0.0..=1.0`).
    pub pressure: f32,
    /// Normalized LuGre tangential friction force magnitude (`>= 0.0`).
    pub friction_force_norm: f32,
}

impl SurfaceContactIntent {
    /// Emit bounded Tier 2 [`DeformPrimitiveKind::Indent`] (`SurfaceIndent`) and
    /// [`DeformPrimitiveKind::SurfaceDrag`] primitives into `out`, respecting `tier1_coverage`.
    pub fn emit_deform_fields(
        &self,
        out: &mut ActorDeformBuffer,
        actor_slot: u32,
        tier1_coverage: DeformTierCoverage,
    ) -> usize {
        let point = sanitize_vec3(Vec3::from_array(self.point_world), Vec3::ZERO);
        let normal = safe_normalize(Vec3::from_array(self.normal_world), Vec3::Z);
        let radius = if self.contact_radius_m.is_finite() {
            self.contact_radius_m
                .clamp(MIN_SURFACE_CONTACT_RADIUS_M, MAX_SURFACE_CONTACT_RADIUS_M)
        } else {
            0.035
        };
        let region_mask = if self.region_mask == 0 {
            DEFORM_REGION_ALL
        } else {
            self.region_mask
        };
        let (tier_gain, tier_flags) =
            tier1_coverage.gain_and_flags_for_region(region_mask, DEFORM_FLAG_VOLUME_PRESERVE);
        let mut emitted = 0usize;

        // 1. Normal indentation pushing inward along `-normal` (`SurfaceIndent`).
        let indent_m = if self.indent_depth_m.is_finite() {
            (self.indent_depth_m.max(0.0) * tier_gain).clamp(0.0, MAX_VERTEX_DISPLACEMENT_M)
        } else {
            0.0
        };
        if indent_m > 1e-4
            && out.push_primitive(DeformFieldPod::new(
                DeformPrimitiveKind::Indent,
                point.to_array(),
                radius,
                (-normal).to_array(),
                indent_m,
                [0.0, 0.0, 0.0],
                2.0,
                actor_slot,
                region_mask,
                tier_flags,
            ))
        {
            emitted += 1;
        }

        // 2. Tangential skin traction (`SurfaceDrag`).
        let raw_drag = sanitize_vec3(Vec3::from_array(self.tangential_drag_m), Vec3::ZERO);
        let tan_drag = raw_drag - normal * raw_drag.dot(normal);
        let drag_mag = (tan_drag.length() * tier_gain).clamp(0.0, MAX_VERTEX_DISPLACEMENT_M);
        if drag_mag > 1e-4 {
            let drag_dir = tan_drag / tan_drag.length();
            let drag_radius = (radius * 1.25).clamp(0.015, MAX_SURFACE_CONTACT_RADIUS_M);
            if out.push_primitive(DeformFieldPod::new(
                DeformPrimitiveKind::SurfaceDrag,
                point.to_array(),
                drag_radius,
                normal.to_array(),
                drag_mag,
                drag_dir.to_array(),
                2.0,
                actor_slot,
                region_mask,
                tier_flags & !DEFORM_FLAG_VOLUME_PRESERVE,
            )) {
                emitted += 1;
            }
        }

        emitted
    }
}

/// Input parameters for unified multi-part contact synthesis ([`synthesize_body_contact`]).
#[derive(Debug)]
pub struct ContactSynthInput<'a> {
    /// Contact synthesis archetype (`hand_body_wrap`, `limb_capsule_wrap`, `surface_press`,
    /// `surface_slide`, or `orifice_seal`).
    pub archetype: ContactArchetype,
    /// Current world transform of the contacting effector (hand, limb endpoint, mouth/pelvis seal).
    pub effector_world: TransformPod,
    /// Optional world rotation of the effector's parent bone (used for parent-local overrides).
    pub effector_parent_rot_world: Option<Quat>,
    /// Optional explicit hand side for [`ContactArchetype::HandBodyWrap`] / hand seals.
    pub hand_side: Option<HandSide>,
    /// Optional limb chain (`LeftHand`, `RightHand`, `LeftFoot`, `RightFoot`) for
    /// [`ContactArchetype::LimbCapsuleWrap`] and [`ContactArchetype::HandBodyWrap`].
    pub source_limb: Option<LimbSlot>,
    /// Optional canonical bone ID of the contacting effector (e.g. `SKEL_HEAD`, `SKEL_PELVIS`).
    pub source_bone_id: Option<u16>,
    /// Optional world-space bones of the source actor for exact chain geometry & parent frames.
    pub source_bones: &'a [(u16, TransformPod)],
    /// Optional skeleton metrics for the source actor (defaults to average metrics when omitted).
    pub source_skeleton: Option<SkeletonMetrics>,
    /// Curved target surface (`ActorBodyVolume` or `.bsdf` `LocalSdfGrid`).
    pub target_surface: SurfaceWrapTarget<'a>,
    /// Optional explicit partner capsule target for [`ContactArchetype::LimbCapsuleWrap`].
    pub target_capsule_override: Option<OrientedCapsule>,
    /// Optional canonical target body-proxy part name (e.g., `"chest"`, `"pelvis"`, `"l_thigh"`).
    pub target_part_name: Option<&'a str>,
    /// Optional explicit opening center & frame (`-Y` = outward opening normal) for `OrificeSeal`.
    pub target_opening_world: Option<TransformPod>,
    /// Elliptical half-axes `[rx_m, rz_m]` of the target opening perimeter for `OrificeSeal`.
    pub opening_radii_m: [f32; 2],
    /// Normalized contact pressure (`0.0` = feather graze, `1.0` = firm press/grip).
    pub pressure: f32,
    /// Maximum allowable soft-tissue squish depth in meters (`0.0` = rigid zero-squish clearance).
    pub max_squish_m: f32,
    /// Contact patch / limb radius override in meters (`<= 0.0` derives from `source_skeleton`).
    pub effector_radius_m: f32,
    /// Active garment state on the target surface (modulates friction & tissue creep).
    pub garment_state: GarmentState,
    /// Active garment thickness in millimeters on the target surface.
    pub garment_thickness_mm: f32,
    /// LuGre-Lite friction model parameters for `SurfaceSlide` / `SurfacePress` traction.
    pub friction_config: LuGreFrictionConfig,
    /// Simulation timestep in seconds (used by stateful LuGre traction).
    pub dt: f32,
}

impl<'a> ContactSynthInput<'a> {
    /// Construct a [`ContactSynthInput`] with deterministic defaults for the given archetype,
    /// effector transform, and target surface.
    pub fn new(
        archetype: ContactArchetype,
        effector_world: TransformPod,
        target_surface: SurfaceWrapTarget<'a>,
    ) -> Self {
        Self {
            archetype,
            effector_world,
            effector_parent_rot_world: None,
            hand_side: None,
            source_limb: None,
            source_bone_id: None,
            source_bones: &[],
            source_skeleton: None,
            target_surface,
            target_capsule_override: None,
            target_part_name: None,
            target_opening_world: None,
            opening_radii_m: [0.025, 0.020],
            pressure: 0.65,
            max_squish_m: DEFAULT_MAX_SQUISH_M,
            effector_radius_m: 0.0,
            garment_state: GarmentState::Removed,
            garment_thickness_mm: 0.0,
            friction_config: LuGreFrictionConfig::default(),
            dt: 1.0 / 60.0,
        }
    }
}

/// Output of [`synthesize_body_contact`], containing parent-local bone overrides (`local_scale: None`),
/// bounded Tier-2-ready [`SurfaceContactIntent`] records, and continuous contact confidence.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContactSynthOutput {
    /// Deterministic parent-local bone pose overrides (`local_scale` is strictly `None`).
    pub bone_overrides: Vec<BonePoseOverride>,
    /// Bounded surface indentation and tangential drag contact intents.
    pub surface_contacts: Vec<SurfaceContactIntent>,
    /// Continuous contact quality / engagement confidence in `[0.0, 1.0]`.
    pub contact_confidence: f32,
    /// Solved world-space effector transform (palm plane, wrapped limb tip, lagged slide site, or seal).
    pub solved_effector_world: Option<TransformPod>,
    /// Solved `[upper, mid, end]` world joint positions for [`ContactArchetype::LimbCapsuleWrap`].
    pub solved_limb_joints: Option<[[f32; 3]; 3]>,
    /// Number of fingers in active surface contact for [`ContactArchetype::HandBodyWrap`] (`0..=5`).
    pub fingers_in_contact: u8,
}

impl ContactSynthOutput {
    /// Clear all output buffers in place while preserving allocated capacity.
    pub fn clear(&mut self) {
        self.bone_overrides.clear();
        self.surface_contacts.clear();
        self.contact_confidence = 0.0;
        self.solved_effector_world = None;
        self.solved_limb_joints = None;
        self.fingers_in_contact = 0;
    }
}

/// Synthesize multi-part body surface contact for any [`ContactArchetype`].
///
/// Deterministic, zero-RDR2-ID, `local_scale: None` guaranteed on all emitted bone overrides.
pub fn synthesize_body_contact(
    input: &ContactSynthInput<'_>,
    friction_state: Option<&mut LuGreFrictionState>,
) -> ContactSynthOutput {
    let mut out = ContactSynthOutput::default();
    synthesize_body_contact_into(input, friction_state, &mut out);
    out
}

/// Zero-reallocation variant of [`synthesize_body_contact`] writing into a reusable `out` buffer.
pub fn synthesize_body_contact_into(
    input: &ContactSynthInput<'_>,
    friction_state: Option<&mut LuGreFrictionState>,
    out: &mut ContactSynthOutput,
) {
    out.clear();
    match input.archetype {
        ContactArchetype::HandBodyWrap => synthesize_hand_body_wrap(input, friction_state, out),
        ContactArchetype::LimbCapsuleWrap => {
            synthesize_limb_capsule_wrap(input, friction_state, out)
        }
        ContactArchetype::SurfacePress => synthesize_surface_press_or_slide(
            input,
            friction_state,
            false,
            out,
        ),
        ContactArchetype::SurfaceSlide => synthesize_surface_press_or_slide(
            input,
            friction_state,
            true,
            out,
        ),
        ContactArchetype::OrificeSeal => synthesize_orifice_seal(input, out),
    }

    // Enforce universal safety invariants across every archetype.
    for ov in &mut out.bone_overrides {
        ov.local_scale = None;
        if !ov.weight.is_finite() {
            ov.weight = 1.0;
        } else {
            ov.weight = ov.weight.clamp(0.0, 1.0);
        }
    }
    if !out.contact_confidence.is_finite() {
        out.contact_confidence = 0.0;
    } else {
        out.contact_confidence = out.contact_confidence.clamp(0.0, 1.0);
    }
}

fn sanitize_vec3(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() { v } else { fallback }
}

fn safe_normalize(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() && v.length_squared() > 1e-10 {
        v.normalize()
    } else {
        fallback
    }
}

fn sanitize_quat(q: Quat) -> Quat {
    if q.is_finite() && q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn safe_rotation_arc(from: Vec3, to: Vec3, fallback_axis: Vec3) -> Quat {
    if !from.is_finite()
        || !to.is_finite()
        || from.length_squared() <= 1e-10
        || to.length_squared() <= 1e-10
    {
        return Quat::IDENTITY;
    }
    let a = from.normalize();
    let b = to.normalize();
    let dot = a.dot(b).clamp(-1.0, 1.0);
    if dot > 0.999999 {
        return Quat::IDENTITY;
    }
    if dot < -0.9999 {
        let mut axis = fallback_axis - a * fallback_axis.dot(a);
        if !axis.is_finite() || axis.length_squared() <= 1e-8 {
            let ortho = if a.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
            axis = a.cross(ortho);
        }
        return Quat::from_axis_angle(safe_normalize(axis, Vec3::X), std::f32::consts::PI);
    }
    sanitize_quat(Quat::from_rotation_arc(a, b))
}

fn sanitize_pressure(p: f32) -> f32 {
    if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.5 }
}

fn sanitize_max_squish(s: f32) -> f32 {
    if s.is_finite() {
        s.clamp(0.0, MAX_VERTEX_DISPLACEMENT_M)
    } else {
        DEFAULT_MAX_SQUISH_M
    }
}

fn resolve_region_mask(part_name: Option<&str>) -> u32 {
    part_name.map_or(DEFORM_REGION_ALL, deform_region_mask_for_part)
}

fn resolve_hand_side(input: &ContactSynthInput<'_>) -> HandSide {
    if let Some(side) = input.hand_side {
        return side;
    }
    if let Some(limb) = input.source_limb {
        return match limb {
            LimbSlot::LeftHand | LimbSlot::LeftFoot => HandSide::Left,
            LimbSlot::RightHand | LimbSlot::RightFoot => HandSide::Right,
        };
    }
    match input.source_bone_id {
        Some(SKEL_L_HAND) => HandSide::Left,
        _ => HandSide::Right,
    }
}

fn find_bone_world(bones: &[(u16, TransformPod)], bone_id: u16) -> Option<TransformPod> {
    bones
        .iter()
        .find_map(|&(id, tf)| (id == bone_id).then_some(tf))
}

fn parent_bone_id_of(bone_id: u16) -> Option<u16> {
    BIPED_V1_PARENTS
        .iter()
        .find_map(|&(id, parent)| (id == bone_id).then_some(parent))
        .flatten()
}

/// Canonical fingertip offsets (matching `subtle_contact.rs` knuckle layout in hand-local frame)
/// used to project fingertip contact intents cleanly onto the wrapped target surface.
const FINGER_KNUCKLE_LOCAL: [Vec3; 5] = [
    Vec3::new(0.036, -0.028, -0.008),
    Vec3::new(0.028, -0.082, 0.0),
    Vec3::new(0.008, -0.086, 0.0),
    Vec3::new(-0.012, -0.082, 0.0),
    Vec3::new(-0.032, -0.074, 0.0),
];
const FINGER_TOTAL_LEN_M: [f32; 5] = [0.084, 0.084, 0.092, 0.086, 0.071];
const FINGER_PATCH_RADII_M: [f32; 5] = [0.015, 0.013, 0.014, 0.013, 0.012];

// ============================================================================
// 1. HandBodyWrap: 15-Phalanx Five-Finger Surface Conforming + Palm/Finger Intents
// ============================================================================

fn synthesize_hand_body_wrap(
    input: &ContactSynthInput<'_>,
    friction_state: Option<&mut LuGreFrictionState>,
    out: &mut ContactSynthOutput,
) {
    let side = resolve_hand_side(input);
    let pressure = sanitize_pressure(input.pressure);
    let max_squish = sanitize_max_squish(input.max_squish_m);
    let region_mask = resolve_region_mask(input.target_part_name);
    let (_, creep_att) = garment_surface_modifiers(input.garment_state, input.garment_thickness_mm);

    let wrap = solve_five_finger_surface_wrap_into(
        input.effector_world,
        side,
        &input.target_surface,
        pressure,
        &mut out.bone_overrides,
    );

    out.fingers_in_contact = wrap.fingers_in_contact;
    out.solved_effector_world = Some(TransformPod::from_glam(
        wrap.palm_target_pos,
        wrap.palm_target_rot,
    ));

    // Sample palm contact point and outward normal on the target surface.
    let (palm_sd, palm_normal) = input
        .target_surface
        .sample_signed_distance(wrap.palm_target_pos)
        .unwrap_or((0.02, safe_normalize(wrap.palm_target_rot * Vec3::Z, Vec3::Z)));
    let palm_surface_pt = wrap.palm_target_pos - palm_normal * palm_sd;

    let raw_eff_sd = input
        .target_surface
        .sample_signed_distance(sanitize_vec3(input.effector_world.position_vec3(), Vec3::ZERO))
        .map_or(0.05, |(d, _)| d);
    let palm_prox = (1.0 - (raw_eff_sd - 0.015).max(0.0) / 0.14).clamp(0.0, 1.0);

    let mut palm_drag = Vec3::ZERO;
    let mut palm_friction_norm = 0.0_f32;
    if let Some(fric) = friction_state {
        let step = fric.step(
            palm_surface_pt,
            palm_normal,
            pressure * palm_prox,
            input.garment_state,
            input.garment_thickness_mm,
            &input.friction_config,
            input.dt,
        );
        // Target skin drags opposite to effector lag vector (along slip direction).
        palm_drag = clamp_vec3_len(-step.tangent_lag_m, MAX_VERTEX_DISPLACEMENT_M);
        palm_friction_norm = step.friction_force_norm;
    }

    let palm_radius = if input.effector_radius_m.is_finite() && input.effector_radius_m > 0.0 {
        input
            .effector_radius_m
            .clamp(MIN_SURFACE_CONTACT_RADIUS_M, MAX_SURFACE_CONTACT_RADIUS_M)
    } else {
        0.045
    };
    let palm_indent = ((pressure * max_squish * palm_prox) * creep_att)
        .clamp(0.0, MAX_VERTEX_DISPLACEMENT_M);

    if palm_prox > 0.05 && (palm_indent > 1e-4 || palm_drag.length_squared() > 1e-8) {
        out.surface_contacts.push(SurfaceContactIntent {
            point_world: palm_surface_pt.to_array(),
            normal_world: palm_normal.to_array(),
            indent_depth_m: palm_indent,
            tangential_drag_m: palm_drag.to_array(),
            contact_radius_m: palm_radius,
            region_mask,
            pressure: pressure * palm_prox,
            friction_force_norm: palm_friction_norm,
        });
    }

    // Emit individual fingertip contact intents for each finger in surface contact.
    let x_flip = match side {
        HandSide::Left => 1.0_f32,
        HandSide::Right => -1.0_f32,
    };
    for i in 0..5 {
        let gap_mm = wrap.finger_contact_gap_mm[i];
        if !gap_mm.is_finite() || gap_mm > 8.0 {
            continue;
        }
        let curl_rad = wrap.finger_curls_deg[i].to_radians();
        let k = FINGER_KNUCKLE_LOCAL[i];
        let knuckle = Vec3::new(k.x * x_flip, k.y, k.z);
        let eff_len = FINGER_TOTAL_LEN_M[i];
        // Approximate distal fingertip position along curl chord for surface projection.
        let local_tip = knuckle
            + Vec3::new(
                0.0,
                -eff_len * (curl_rad * 0.5).cos(),
                -eff_len * (curl_rad * 0.5).sin(),
            );
        let tip_world = wrap.palm_target_pos + wrap.palm_target_rot * local_tip;
        let (tip_sd, tip_n) = input
            .target_surface
            .sample_signed_distance(tip_world)
            .unwrap_or((0.0, palm_normal));
        let tip_surf = tip_world - tip_n * tip_sd;
        let contact_scale = (1.0 - (gap_mm.max(0.0) / 8.0)).clamp(0.0, 1.0);
        let tip_indent = ((pressure * max_squish * 0.65 * contact_scale) * creep_att)
            .clamp(0.0, (MAX_VERTEX_DISPLACEMENT_M * 0.5).min(0.015));
        let tip_drag = palm_drag * (0.65 * contact_scale);

        if tip_indent > 1e-4 || tip_drag.length_squared() > 1e-8 {
            out.surface_contacts.push(SurfaceContactIntent {
                point_world: tip_surf.to_array(),
                normal_world: tip_n.to_array(),
                indent_depth_m: tip_indent,
                tangential_drag_m: tip_drag.to_array(),
                contact_radius_m: FINGER_PATCH_RADII_M[i],
                region_mask,
                pressure: pressure * contact_scale,
                friction_force_norm: palm_friction_norm * contact_scale,
            });
        }
    }

    let finger_ratio = f32::from(wrap.fingers_in_contact) / 5.0;
    out.contact_confidence = (0.45 * palm_prox + 0.55 * finger_ratio).clamp(0.0, 1.0);
}

// ============================================================================
// 2. LimbCapsuleWrap: Zero-Interpenetration Arm/Leg Wrap Around Partner Capsule/Torso
// ============================================================================

#[derive(Debug, Clone, Copy)]
enum WrapObstacle<'a> {
    ExplicitCapsule(OrientedCapsule),
    BodyVolume {
        volume: &'a ActorBodyVolume,
        preferred_part: Option<&'a str>,
    },
    SurfaceOnly,
}

impl WrapObstacle<'_> {
    /// Return the deepest penetrating contact (`signed_distance_m < 0.0`) against `probe_cap`,
    /// or `None` when completely clear.
    fn deepest_penetration(
        &self,
        probe_cap: &OrientedCapsule,
        target_surface: &SurfaceWrapTarget<'_>,
    ) -> Option<VolumePairContact> {
        match self {
            Self::ExplicitCapsule(cap) => {
                let c = capsule_vs_capsule(probe_cap, cap);
                (c.signed_distance_m.is_finite() && c.signed_distance_m < 0.0).then_some(c)
            }
            Self::BodyVolume {
                volume,
                preferred_part,
            } => {
                let mut deepest: Option<VolumePairContact> = None;
                let mut consider = |c: VolumePairContact| {
                    if c.signed_distance_m.is_finite()
                        && c.signed_distance_m < 0.0
                        && deepest.is_none_or(|d| c.signed_distance_m < d.signed_distance_m)
                    {
                        deepest = Some(c);
                    }
                };
                if let Some(part) = *preferred_part {
                    if let Some(cap) = volume.capsule_by_name(part) {
                        consider(capsule_vs_capsule(probe_cap, cap));
                    } else if let Some(ell) = volume.ellipsoid_by_name(part) {
                        consider(capsule_vs_ellipsoid(probe_cap, ell));
                    }
                }
                // Always prevent slicing through partner torso ellipsoids during wrapping.
                for (_, ell) in volume.ellipsoids() {
                    consider(capsule_vs_ellipsoid(probe_cap, ell));
                }
                if preferred_part.is_none() {
                    for (_, cap) in volume.capsules() {
                        consider(capsule_vs_capsule(probe_cap, cap));
                    }
                }
                deepest
            }
            Self::SurfaceOnly => {
                let p0 = Vec3::from_array(probe_cap.start);
                let p1 = Vec3::from_array(probe_cap.end);
                let r = probe_cap.radius.max(0.0);
                let mut deepest: Option<VolumePairContact> = None;
                for i in 0..=4 {
                    let t = i as f32 * 0.25;
                    let pt = p0.lerp(p1, t);
                    if let Some((sd, n)) = target_surface.sample_signed_distance(pt) {
                        let eff_sd = sd - r;
                        if eff_sd.is_finite()
                            && eff_sd < 0.0
                            && deepest.is_none_or(|d| eff_sd < d.signed_distance_m)
                        {
                            let surf = pt - n * sd;
                            deepest = Some(VolumePairContact {
                                signed_distance_m: eff_sd,
                                penetration_mm: -eff_sd * 1000.0,
                                witness_a: (pt - n * r).to_array(),
                                witness_b: surf.to_array(),
                                normal: n.to_array(),
                            });
                        }
                    }
                }
                deepest
            }
        }
    }

    /// Sample closest surface contact (even when separated) for emitting `SurfaceContactIntent`.
    fn closest_contact(
        &self,
        probe_cap: &OrientedCapsule,
        target_surface: &SurfaceWrapTarget<'_>,
    ) -> Option<VolumePairContact> {
        match self {
            Self::ExplicitCapsule(cap) => {
                let c = capsule_vs_capsule(probe_cap, cap);
                c.signed_distance_m.is_finite().then_some(c)
            }
            Self::BodyVolume {
                volume,
                preferred_part,
            } => {
                let mut best: Option<VolumePairContact> = None;
                let consider = |best: &mut Option<VolumePairContact>, c: VolumePairContact| {
                    if c.signed_distance_m.is_finite()
                        && best.is_none_or(|b| c.signed_distance_m < b.signed_distance_m)
                    {
                        *best = Some(c);
                    }
                };
                if let Some(part) = *preferred_part {
                    if let Some(cap) = volume.capsule_by_name(part) {
                        consider(&mut best, capsule_vs_capsule(probe_cap, cap));
                    } else if let Some(ell) = volume.ellipsoid_by_name(part) {
                        consider(&mut best, capsule_vs_ellipsoid(probe_cap, ell));
                    }
                }
                for (_, ell) in volume.ellipsoids() {
                    consider(&mut best, capsule_vs_ellipsoid(probe_cap, ell));
                }
                if best.is_none() {
                    for (_, cap) in volume.capsules() {
                        consider(&mut best, capsule_vs_capsule(probe_cap, cap));
                    }
                }
                best
            }
            Self::SurfaceOnly => {
                let mid = (Vec3::from_array(probe_cap.start) + Vec3::from_array(probe_cap.end)) * 0.5;
                target_surface
                    .sample_signed_distance(mid)
                    .map(|(sd, n)| {
                        let eff_sd = sd - probe_cap.radius.max(0.0);
                        VolumePairContact {
                            signed_distance_m: eff_sd,
                            penetration_mm: (-eff_sd).max(0.0) * 1000.0,
                            witness_a: (mid - n * probe_cap.radius.max(0.0)).to_array(),
                            witness_b: (mid - n * sd).to_array(),
                            normal: n.to_array(),
                        }
                    })
            }
        }
    }
}

fn synthesize_limb_capsule_wrap(
    input: &ContactSynthInput<'_>,
    friction_state: Option<&mut LuGreFrictionState>,
    out: &mut ContactSynthOutput,
) {
    let limb = input.source_limb.unwrap_or(match input.hand_side {
        Some(HandSide::Left) => LimbSlot::LeftHand,
        _ => LimbSlot::RightHand,
    });
    let (upper_id, mid_id, end_id) = limb_chain_bone_ids(limb);
    let skel = input
        .source_skeleton
        .unwrap_or_else(SkeletonMetrics::preset_average);
    let fallback_bones = default_biped_bones(TransformPod::IDENTITY, skel);
    let get_bone = |id: u16| -> TransformPod {
        find_bone_world(input.source_bones, id)
            .or_else(|| find_bone_world(&fallback_bones, id))
            .unwrap_or(TransformPod::IDENTITY)
    };

    let upper_tf = get_bone(upper_id);
    let mid_tf = get_bone(mid_id);
    let end_tf = get_bone(end_id);

    let parent_rot = input.effector_parent_rot_world.unwrap_or_else(|| {
        parent_bone_id_of(upper_id)
            .map(|pid| get_bone(pid).rotation_quat())
            .unwrap_or(Quat::IDENTITY)
    });

    let p_upper = sanitize_vec3(upper_tf.position_vec3(), Vec3::ZERO);
    let p_mid0 = sanitize_vec3(mid_tf.position_vec3(), p_upper + Vec3::new(0.0, 0.0, -0.30));
    let p_end0 = sanitize_vec3(end_tf.position_vec3(), p_mid0 + Vec3::new(0.0, 0.0, -0.28));
    let r_upper0 = sanitize_quat(upper_tf.rotation_quat());
    let r_mid0 = sanitize_quat(mid_tf.rotation_quat());
    let r_end0 = sanitize_quat(end_tf.rotation_quat());

    let upper_len = (p_mid0 - p_upper).length().max(0.08);
    let lower_len = (p_end0 - p_mid0).length().max(0.08);
    let total_reach = upper_len + lower_len;

    let is_arm = matches!(limb, LimbSlot::LeftHand | LimbSlot::RightHand);
    let is_left = matches!(limb, LimbSlot::LeftHand | LimbSlot::LeftFoot);
    let (upper_r, lower_r) = if input.effector_radius_m.is_finite() && input.effector_radius_m > 0.0 {
        let r = input.effector_radius_m.clamp(0.015, 0.14);
        (r, (r * 0.88).max(0.014))
    } else if is_arm {
        let arm_r = (skel.effective_arm_radius_mm() as f32 / 1000.0).max(0.025);
        (arm_r, (arm_r * 0.84).max(0.020))
    } else {
        let thigh_r = (skel.effective_thigh_radius_mm() as f32 / 1000.0).max(0.040);
        (thigh_r, (thigh_r * 0.78).max(0.030))
    };

    let pressure = sanitize_pressure(input.pressure);
    let max_squish = sanitize_max_squish(input.max_squish_m);
    let squish_m = (pressure * max_squish).clamp(0.0, (lower_r * 0.40).min(MAX_VERTEX_DISPLACEMENT_M));

    // Effective capsule clearance radii encoding `limb_radius + target_radius - squish_m`.
    let upper_eff_r = (upper_r - squish_m).max(0.0);
    let lower_eff_r = (lower_r - squish_m).max(0.0);

    let obstacle = if let Some(cap) = input.target_capsule_override {
        WrapObstacle::ExplicitCapsule(cap)
    } else if let SurfaceWrapTarget::BodyVolume(vol) = input.target_surface {
        WrapObstacle::BodyVolume {
            volume: vol,
            preferred_part: input.target_part_name,
        }
    } else {
        WrapObstacle::SurfaceOnly
    };

    let mut target_end = sanitize_vec3(input.effector_world.position_vec3(), p_end0);

    // Project target endpoint out onto the `lower_r + target_r - squish_m` wrap shell.
    for _ in 0..3 {
        let end_probe = OrientedCapsule {
            start: target_end.to_array(),
            end: target_end.to_array(),
            radius: lower_eff_r,
        };
        let Some(pen) = obstacle.deepest_penetration(&end_probe, &input.target_surface) else {
            break;
        };
        let n = safe_normalize(Vec3::from_array(pen.normal), Vec3::NEG_Y);
        target_end += n * (-pen.signed_distance_m + 0.001);
    }

    // Clamp target within kinematic reach while leaving bend slack for curved wrapping.
    let to_tgt = target_end - p_upper;
    let max_wrap_reach = total_reach * 0.985;
    if to_tgt.length() > max_wrap_reach && to_tgt.length() > 1e-5 {
        target_end = p_upper + to_tgt.normalize() * max_wrap_reach;
    }

    // Initial ergonomic bend pole derived from current pose or anatomical lateral direction.
    let side_sign = if is_left { 1.0_f32 } else { -1.0_f32 };
    let default_pole_offset = if is_arm {
        Vec3::new(side_sign * 0.24, 0.22, -0.22)
    } else {
        Vec3::new(side_sign * 0.12, -0.38, -0.18)
    };
    let ref_rot = find_bone_world(input.source_bones, if is_arm { SKEL_SPINE3 } else { SKEL_PELVIS })
        .map_or(parent_rot, |tf| sanitize_quat(tf.rotation_quat()));
    let mut pole = {
        let chord = target_end - p_upper;
        let cur_rel = p_mid0 - p_upper;
        let perp = if chord.length_squared() > 1e-6 {
            let u = chord.normalize();
            cur_rel - u * cur_rel.dot(u)
        } else {
            Vec3::ZERO
        };
        if perp.length_squared() > 1e-4 {
            p_upper + perp.normalize() * 0.35
        } else {
            p_upper + ref_rot * default_pole_offset
        }
    };

    // Analytic Two-Bone IK + iterative zero-interpenetration pole bowing & surface wrap.
    let mut solved_mid = p_mid0;
    let mut solved_end = target_end;

    for iter in 0..10 {
        let ik = solve_two_bone_ik(p_upper, target_end, pole, upper_len, lower_len);
        solved_mid = Vec3::from_array(ik.mid_joint);
        solved_end = Vec3::from_array(ik.end_effector);

        let lower_cap = OrientedCapsule {
            start: solved_mid.to_array(),
            end: solved_end.to_array(),
            radius: lower_eff_r,
        };
        // Trim the very proximal 15% of the upper capsule so shoulder/hip proximity doesn't
        // falsely fight elbow/forearm clearing when the root joint already touches the partner.
        let upper_cap = OrientedCapsule {
            start: p_upper.lerp(solved_mid, 0.15).to_array(),
            end: solved_mid.to_array(),
            radius: upper_eff_r,
        };

        let pen_lower = obstacle.deepest_penetration(&lower_cap, &input.target_surface);
        let pen_upper = obstacle.deepest_penetration(&upper_cap, &input.target_surface);
        let deepest = match (pen_lower, pen_upper) {
            (Some(a), Some(b)) => {
                if a.signed_distance_m <= b.signed_distance_m {
                    Some((a, true))
                } else {
                    Some((b, false))
                }
            }
            (Some(a), None) => Some((a, true)),
            (None, Some(b)) => Some((b, false)),
            (None, None) => None,
        };

        let Some((contact, is_lower)) = deepest else {
            break;
        };
        let n = safe_normalize(Vec3::from_array(contact.normal), Vec3::NEG_Y);
        let depth = (-contact.signed_distance_m).max(0.0);

        // 1. Bow the elbow/knee pole smoothly outward along the contact normal.
        let desired_pole = solved_mid + n * (depth + 0.04);
        let chord = target_end - p_upper;
        let cand_pole = if chord.length_squared() > 1e-6 {
            let u = chord.normalize();
            let rel = desired_pole - p_upper;
            let perp = rel - u * rel.dot(u);
            if perp.length_squared() > 1e-5 {
                p_upper + perp.normalize() * (perp.length().max(0.28))
            } else {
                let ortho = safe_normalize(u.cross(Vec3::Z), Vec3::X);
                p_upper + ortho * 0.32
            }
        } else {
            desired_pole
        };
        if cand_pole.is_finite() {
            pole = cand_pole;
        }

        // 2. If the chord itself cuts through the capsule (high extension or persistent overlap),
        //    push the wrap endpoint tangentially/outward along `n` so the forearm/calf wraps
        //    cleanly around the outer shell without interpenetrating.
        if is_lower && (iter >= 1 || chord.length() > total_reach * 0.85) {
            let pull_step = depth + 0.004;
            target_end += n * pull_step;
            let new_chord = target_end - p_upper;
            if new_chord.length() > max_wrap_reach && new_chord.length() > 1e-5 {
                target_end = p_upper + new_chord.normalize() * max_wrap_reach;
            }
            // Re-project endpoint outside target capsule after reach clamp.
            let ep = OrientedCapsule {
                start: target_end.to_array(),
                end: target_end.to_array(),
                radius: lower_eff_r,
            };
            if let Some(ep_pen) = obstacle.deepest_penetration(&ep, &input.target_surface) {
                let en = safe_normalize(Vec3::from_array(ep_pen.normal), n);
                target_end += en * (-ep_pen.signed_distance_m + 0.001);
            }
        }
    }

    // Final bone-length-preserving geometric clearance polish (guarantees zero capsule overlap
    // even for extreme cross-torso wrap targets).
    for _ in 0..4 {
        let lower_cap = OrientedCapsule {
            start: solved_mid.to_array(),
            end: solved_end.to_array(),
            radius: lower_eff_r,
        };
        let Some(pen) = obstacle.deepest_penetration(&lower_cap, &input.target_surface) else {
            break;
        };
        let n = safe_normalize(Vec3::from_array(pen.normal), Vec3::NEG_Y);
        let push = -pen.signed_distance_m + 0.002;
        let mid_pushed = solved_mid + n * (push * 0.65);
        solved_mid = p_upper + safe_normalize(mid_pushed - p_upper, Vec3::NEG_Z) * upper_len;
        let end_pushed = solved_end + n * push;
        solved_end = solved_mid + safe_normalize(end_pushed - solved_mid, Vec3::NEG_Z) * lower_len;
    }

    // Convert solved `(p_upper, solved_mid, solved_end)` into parent-local rotations for
    // `(upper_id, mid_id, end_id)` with exact FK segment parity and `local_scale: None`.
    let seg_u0 = p_mid0 - p_upper;
    let seg_u1 = solved_mid - p_upper;
    let dq_u = safe_rotation_arc(seg_u0, seg_u1, r_upper0 * Vec3::X);
    let mut r_upper_w = sanitize_quat(dq_u * r_upper0);

    // Align anatomical hinge axis (`+X`) to bend-plane normal so elbow/knee bends naturally.
    let seg_l1 = solved_end - solved_mid;
    if seg_u1.length_squared() > 1e-8 && seg_l1.length_squared() > 1e-8 {
        let u_dir = seg_u1.normalize();
        let bend_n = if is_arm {
            seg_l1.cross(u_dir)
        } else {
            u_dir.cross(seg_l1)
        };
        if bend_n.length_squared() > 1e-6 {
            let cur_x_raw = r_upper_w * Vec3::X;
            let cur_x = cur_x_raw - u_dir * cur_x_raw.dot(u_dir);
            let des_x = bend_n - u_dir * bend_n.dot(u_dir);
            if cur_x.length_squared() > 1e-6 && des_x.length_squared() > 1e-6 {
                let twist_q = safe_rotation_arc(cur_x, des_x, u_dir);
                r_upper_w = sanitize_quat(twist_q * r_upper_w);
            }
        }
    }

    let local_rot_upper = sanitize_quat(parent_rot.conjugate() * r_upper_w);

    let local_rot_mid0 = sanitize_quat(r_upper0.conjugate() * r_mid0);
    let r_mid_pre = sanitize_quat(r_upper_w * local_rot_mid0);
    let seg_l_pre = (r_upper_w * (r_upper0.conjugate() * (p_end0 - p_mid0))).normalize_or(Vec3::NEG_Z);
    let dq_m = safe_rotation_arc(seg_l_pre, seg_l1, r_mid_pre * Vec3::X);
    let r_mid_w = sanitize_quat(dq_m * r_mid_pre);
    let local_rot_mid = sanitize_quat(r_upper_w.conjugate() * r_mid_w);

    // Align hand/foot dorsal face (`+Z`) cleanly to target outward normal at `solved_end`.
    let local_rot_end0 = sanitize_quat(r_mid0.conjugate() * r_end0);
    let r_end_pre = sanitize_quat(r_mid_w * local_rot_end0);
    let final_lower_cap = OrientedCapsule {
        start: solved_mid.to_array(),
        end: solved_end.to_array(),
        radius: lower_r,
    };
    let contact_opt = obstacle.closest_contact(&final_lower_cap, &input.target_surface);
    let surf_normal = contact_opt
        .map(|c| safe_normalize(Vec3::from_array(c.normal), Vec3::Z))
        .unwrap_or(Vec3::Z);
    let align_end = safe_rotation_arc(r_end_pre * Vec3::Z, surf_normal, r_end_pre * Vec3::X);
    let r_end_w = sanitize_quat(align_end * r_end_pre);
    let local_rot_end = sanitize_quat(r_mid_w.conjugate() * r_end_w);

    out.bone_overrides.push(BonePoseOverride {
        bone_id: upper_id,
        local_translation: None,
        local_rotation: Some(local_rot_upper.to_array()),
        local_scale: None,
        weight: 1.0,
    });
    out.bone_overrides.push(BonePoseOverride {
        bone_id: mid_id,
        local_translation: None,
        local_rotation: Some(local_rot_mid.to_array()),
        local_scale: None,
        weight: 1.0,
    });
    out.bone_overrides.push(BonePoseOverride {
        bone_id: end_id,
        local_translation: None,
        local_rotation: Some(local_rot_end.to_array()),
        local_scale: None,
        weight: 1.0,
    });

    out.solved_effector_world = Some(TransformPod::from_glam(solved_end, r_end_w));
    out.solved_limb_joints = Some([
        p_upper.to_array(),
        solved_mid.to_array(),
        solved_end.to_array(),
    ]);

    // Emit bounded surface contact intent at the forearm/calf wrap contact site.
    let region_mask = resolve_region_mask(input.target_part_name);
    let (_, creep_att) = garment_surface_modifiers(input.garment_state, input.garment_thickness_mm);
    if let Some(contact) = contact_opt {
        let surf_pt = sanitize_vec3(Vec3::from_array(contact.witness_b), solved_mid);
        let gap_m = contact.signed_distance_m.max(0.0);
        let prox = (1.0 - gap_m / 0.06).clamp(0.0, 1.0);
        let indent_m = ((contact.penetration_mm * 0.001 + pressure * squish_m * prox) * creep_att)
            .clamp(0.0, MAX_VERTEX_DISPLACEMENT_M.min(max_squish.max(0.006) * 1.5));

        let mut drag = Vec3::ZERO;
        let mut fric_norm = 0.0_f32;
        if let Some(fric) = friction_state {
            let step = fric.step(
                surf_pt,
                surf_normal,
                pressure * prox,
                input.garment_state,
                input.garment_thickness_mm,
                &input.friction_config,
                input.dt,
            );
            drag = clamp_vec3_len(-step.tangent_lag_m, MAX_VERTEX_DISPLACEMENT_M);
            fric_norm = step.friction_force_norm;
        }

        if prox > 0.05
            && (indent_m > 1e-4 || drag.length_squared() > 1e-8 || (prox > 0.20 && pressure > 0.05))
        {
            out.surface_contacts.push(SurfaceContactIntent {
                point_world: surf_pt.to_array(),
                normal_world: surf_normal.to_array(),
                indent_depth_m: indent_m,
                tangential_drag_m: drag.to_array(),
                contact_radius_m: (lower_r * 1.45)
                    .clamp(MIN_SURFACE_CONTACT_RADIUS_M, MAX_SURFACE_CONTACT_RADIUS_M),
                region_mask,
                pressure: pressure * prox,
                friction_force_norm: fric_norm,
            });
        }
        out.contact_confidence = (prox * (0.40 + 0.60 * pressure)).clamp(0.0, 1.0);
    } else {
        out.contact_confidence = 0.0;
    }
}

// ============================================================================
// 3. SurfacePress & SurfaceSlide: Normal Indentation + LuGre Tangential Traction
// ============================================================================

fn synthesize_surface_press_or_slide(
    input: &ContactSynthInput<'_>,
    friction_state: Option<&mut LuGreFrictionState>,
    is_slide: bool,
    out: &mut ContactSynthOutput,
) {
    let eff_pos = sanitize_vec3(input.effector_world.position_vec3(), Vec3::ZERO);
    let eff_rot = sanitize_quat(input.effector_world.rotation_quat());
    let pressure = sanitize_pressure(input.pressure);
    let max_squish = sanitize_max_squish(input.max_squish_m);
    let region_mask = resolve_region_mask(input.target_part_name);
    let (_, creep_att) = garment_surface_modifiers(input.garment_state, input.garment_thickness_mm);

    let contact_radius = if input.effector_radius_m.is_finite() && input.effector_radius_m > 0.0 {
        input
            .effector_radius_m
            .clamp(MIN_SURFACE_CONTACT_RADIUS_M, MAX_SURFACE_CONTACT_RADIUS_M)
    } else {
        0.038
    };

    let Some((sd, surf_normal)) = input.target_surface.sample_signed_distance(eff_pos) else {
        out.solved_effector_world = Some(input.effector_world);
        out.contact_confidence = 0.0;
        return;
    };

    let surf_normal = safe_normalize(surf_normal, Vec3::Z);
    let surf_point = eff_pos - surf_normal * sd;

    // Proximity gate smoothly attenuating outside the active touch shell.
    let touch_envelope = (contact_radius + 0.035).max(0.05);
    let prox = if sd <= 0.0 {
        1.0
    } else {
        (1.0 - sd / touch_envelope).clamp(0.0, 1.0)
    };
    let eff_pressure = (pressure * prox).clamp(0.0, 1.0);

    // Normal indentation depth: bounded strictly by `max_squish` and `MAX_VERTEX_DISPLACEMENT_M`.
    let raw_pen_m = (-sd).max(0.0);
    let press_gain = if is_slide { 0.72 } else { 1.0 };
    let max_allowed_indent = MAX_VERTEX_DISPLACEMENT_M.min(max_squish.max(0.004) * 1.5);
    let indent_depth_m = ((raw_pen_m + eff_pressure * max_squish * press_gain) * creep_att)
        .clamp(0.0, max_allowed_indent);

    // Stateful LuGre-Lite tangential traction.
    let mut effector_lag = Vec3::ZERO;
    let mut skin_drag = Vec3::ZERO;
    let mut friction_force_norm = 0.0_f32;
    if let Some(fric) = friction_state {
        let step = fric.step(
            surf_point,
            surf_normal,
            eff_pressure,
            input.garment_state,
            input.garment_thickness_mm,
            &input.friction_config,
            input.dt,
        );
        let drag_scale = if is_slide { 1.0 } else { 0.35 };
        effector_lag = step.tangent_lag_m * drag_scale;
        // Target skin stretches opposite to effector lag (along the effector's slip vector).
        skin_drag = clamp_vec3_len(
            -step.tangent_lag_m * drag_scale * creep_att,
            MAX_VERTEX_DISPLACEMENT_M.min(input.friction_config.max_lag_m.max(0.0)),
        );
        friction_force_norm = step.friction_force_norm;
    }

    // Project solved effector onto compliant contact surface + LuGre tangential lag.
    let surface_clearance = (contact_radius * 0.35 - indent_depth_m * 0.5).max(0.0);
    let solved_pos = surf_point + surf_normal * surface_clearance + effector_lag;

    // Align effector contact face cleanly to `-surf_normal`.
    let contact_axis_local = match input.source_bone_id {
        Some(SKEL_L_HAND | SKEL_R_HAND) => Vec3::NEG_Z,
        None if matches!(
            input.source_limb,
            Some(LimbSlot::LeftHand | LimbSlot::RightHand)
        ) =>
        {
            Vec3::NEG_Z
        }
        _ => Vec3::NEG_Y,
    };
    let cur_contact_world = safe_normalize(eff_rot * contact_axis_local, Vec3::NEG_Y);
    let align_q = safe_rotation_arc(cur_contact_world, -surf_normal, eff_rot * Vec3::X);
    let solved_rot = sanitize_quat(Quat::IDENTITY.slerp(align_q, eff_pressure) * eff_rot);

    out.solved_effector_world = Some(TransformPod::from_glam(solved_pos, solved_rot));

    // Optionally emit a parent-local alignment override when a source bone ID is provided.
    if let Some(bone_id) = input.source_bone_id {
        if eff_pressure > 1e-3 {
            let parent_rot = input.effector_parent_rot_world.unwrap_or_else(|| {
                parent_bone_id_of(bone_id)
                    .and_then(|pid| find_bone_world(input.source_bones, pid))
                    .map_or(Quat::IDENTITY, |tf| sanitize_quat(tf.rotation_quat()))
            });
            let local_rot = sanitize_quat(parent_rot.conjugate() * solved_rot);
            out.bone_overrides.push(BonePoseOverride {
                bone_id,
                local_translation: None,
                local_rotation: Some(local_rot.to_array()),
                local_scale: None,
                weight: eff_pressure,
            });
        }
    }

    if prox > 0.05 && (indent_depth_m > 1e-4 || skin_drag.length_squared() > 1e-8) {
        out.surface_contacts.push(SurfaceContactIntent {
            point_world: surf_point.to_array(),
            normal_world: surf_normal.to_array(),
            indent_depth_m,
            tangential_drag_m: skin_drag.to_array(),
            contact_radius_m: contact_radius,
            region_mask,
            pressure: eff_pressure,
            friction_force_norm,
        });
    }

    out.contact_confidence = (prox * (0.35 + 0.65 * pressure)).clamp(0.0, 1.0);
}

// ============================================================================
// 4. OrificeSeal: Perimeter Compliance Aligning Hand/Mouth/Pelvis to Opening Normal
// ============================================================================

fn synthesize_orifice_seal(input: &ContactSynthInput<'_>, out: &mut ContactSynthOutput) {
    let eff_pos = sanitize_vec3(input.effector_world.position_vec3(), Vec3::ZERO);
    let eff_rot = sanitize_quat(input.effector_world.rotation_quat());
    let pressure = sanitize_pressure(input.pressure);
    let max_squish = sanitize_max_squish(input.max_squish_m);
    let region_mask = resolve_region_mask(input.target_part_name);
    let (_, creep_att) = garment_surface_modifiers(input.garment_state, input.garment_thickness_mm);

    // Resolve target opening center, outward normal, and tangent basis `(u_axis, v_axis)`.
    let (open_pos, open_normal, u_axis, v_axis) = if let Some(opening_tf) =
        input.target_opening_world
    {
        let pos = sanitize_vec3(opening_tf.position_vec3(), eff_pos);
        let rot = sanitize_quat(opening_tf.rotation_quat());
        // Canonical `-Y` forward points outward along the opening normal.
        let n = safe_normalize(rot * Vec3::NEG_Y, Vec3::NEG_Y);
        let u = safe_normalize(rot * Vec3::X, Vec3::X);
        let v = safe_normalize(n.cross(u), Vec3::Z);
        (pos, n, u, v)
    } else if let Some((sd, n)) = input.target_surface.sample_signed_distance(eff_pos) {
        let n = safe_normalize(n, Vec3::NEG_Y);
        let pos = eff_pos - n * sd;
        let ref_v = if n.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
        let u = safe_normalize(ref_v.cross(n), Vec3::X);
        let v = safe_normalize(n.cross(u), Vec3::Z);
        (pos, n, u, v)
    } else {
        out.solved_effector_world = Some(input.effector_world);
        out.contact_confidence = 0.0;
        return;
    };

    let rx = if input.opening_radii_m[0].is_finite() && input.opening_radii_m[0] > 0.0 {
        input.opening_radii_m[0].clamp(0.006, 0.12)
    } else {
        0.025
    };
    let rz = if input.opening_radii_m[1].is_finite() && input.opening_radii_m[1] > 0.0 {
        input.opening_radii_m[1].clamp(0.006, 0.12)
    } else {
        0.020
    };

    let bone_id = input.source_bone_id.unwrap_or(match input.source_limb {
        Some(LimbSlot::LeftHand) => SKEL_L_HAND,
        Some(LimbSlot::RightHand) => SKEL_R_HAND,
        _ => SKEL_HEAD,
    });
    let is_hand_seal = matches!(bone_id, SKEL_L_HAND | SKEL_R_HAND);
    // Palmar `-Z` for hands; anterior `-Y` for mouth (`SKEL_HEAD`) / pelvis (`SKEL_PELVIS`).
    let seal_face_local = if is_hand_seal { Vec3::NEG_Z } else { Vec3::NEG_Y };

    let dist_to_opening = (eff_pos - open_pos).length();
    let prox = (1.0 - (dist_to_opening / 0.18)).clamp(0.0, 1.0);
    let seal_blend = (prox * (0.40 + 0.60 * pressure)).clamp(0.0, 1.0);

    // Align seal face cleanly against `-open_normal` (face-to-face normal opposition).
    let cur_face_world = safe_normalize(eff_rot * seal_face_local, Vec3::NEG_Y);
    let desired_face_world = -open_normal;
    let align_q = safe_rotation_arc(cur_face_world, desired_face_world, eff_rot * Vec3::X);
    let align_pos = if align_q.w < 0.0 { -align_q } else { align_q };
    let solved_rot = sanitize_quat(Quat::IDENTITY.slerp(align_pos, seal_blend) * eff_rot);

    // Compliant seal standoff: gently seats onto perimeter with pressure-controlled compression.
    let seal_offset_m = (1.0 - pressure) * 0.008 - pressure * max_squish * 0.40;
    let solved_pos = open_pos + open_normal * seal_offset_m;
    out.solved_effector_world = Some(TransformPod::from_glam(solved_pos, solved_rot));

    // Parent-local bone override for the sealing bone (`local_scale: None`).
    let parent_rot = input.effector_parent_rot_world.unwrap_or_else(|| {
        parent_bone_id_of(bone_id)
            .and_then(|pid| find_bone_world(input.source_bones, pid))
            .map_or(Quat::IDENTITY, |tf| sanitize_quat(tf.rotation_quat()))
    });
    let local_rot = sanitize_quat(parent_rot.conjugate() * solved_rot);
    out.bone_overrides.push(BonePoseOverride {
        bone_id,
        local_translation: None,
        local_rotation: Some(local_rot.to_array()),
        local_scale: None,
        weight: seal_blend.max(0.01),
    });

    // Emit 4 elliptical perimeter seal compliance contact intents (`±rx * u`, `±rz * v`).
    let rim_indent = ((pressure * max_squish * 0.75 * prox) * creep_att)
        .clamp(0.0, MAX_VERTEX_DISPLACEMENT_M.min(0.025));
    let rim_radius = ((rx + rz) * 0.55).clamp(MIN_SURFACE_CONTACT_RADIUS_M, 0.08);
    if prox > 0.05 && rim_indent > 1e-4 {
        let rim_offsets = [
            u_axis * rx,
            -u_axis * rx,
            v_axis * rz,
            -v_axis * rz,
        ];
        for off in rim_offsets {
            let rim_pt = open_pos + off;
            let outward_rim = safe_normalize(off, u_axis);
            // Subtle radial perimeter compliance drag away from opening center.
            let radial_drag = outward_rim * (rim_indent * 0.35);
            out.surface_contacts.push(SurfaceContactIntent {
                point_world: rim_pt.to_array(),
                normal_world: open_normal.to_array(),
                indent_depth_m: rim_indent,
                tangential_drag_m: radial_drag.to_array(),
                contact_radius_m: rim_radius,
                region_mask,
                pressure: pressure * prox,
                friction_force_norm: 0.0,
            });
        }
    }

    let solved_face_world = safe_normalize(solved_rot * seal_face_local, Vec3::NEG_Y);
    let align_cos = solved_face_world.dot(desired_face_world).clamp(0.0, 1.0);
    out.contact_confidence = (prox * (0.45 + 0.55 * align_cos)).clamp(0.0, 1.0);
}

fn clamp_vec3_len(v: Vec3, max_len: f32) -> Vec3 {
    if !v.is_finite() || !max_len.is_finite() || max_len <= 0.0 {
        return Vec3::ZERO;
    }
    let len = v.length();
    if len > max_len && len > 1e-8 {
        v * (max_len / len)
    } else {
        v
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use backlot_bridge::{
        bones::{
            SKEL_L_CALF, SKEL_L_FOOT, SKEL_L_HAND, SKEL_L_THIGH, SKEL_R_FOREARM, SKEL_R_HAND,
            SKEL_R_UPPER_ARM,
        },
        EntityHandle,
    };

    use super::*;
    use crate::{
        deform_field::{evaluate_deform_vertex_cpu, DEFORM_REGION_PELVIS_LOWER, DEFORM_REGION_TORSO_CHEST},
        local_sdf::LocalSdfGrid,
        manifest::PostureState,
        pose_eval::evaluate_actor_rig_pose,
    };

    fn make_partner_volume(origin: Vec3, yaw_rad: f32, skel: SkeletonMetrics) -> ActorBodyVolume {
        let rig = evaluate_actor_rig_pose(
            "partner",
            EntityHandle::new(2, 1),
            TransformPod::from_glam(origin, Quat::from_rotation_z(yaw_rad)),
            skel,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        ActorBodyVolume::from_rig_pose(&rig, skel)
    }

    #[test]
    fn hand_body_wrap_emits_all_15_finger_phalanges_and_palm_finger_intents() {
        let partner = make_partner_volume(Vec3::ZERO, 0.0, SkeletonMetrics::preset_heavy());
        let chest_c = Vec3::from_array(partner.chest.center);
        let hand_tf = TransformPod::from_glam(
            chest_c + Vec3::new(0.0, -(partner.chest.radii[1] + 0.025), 0.0),
            Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
        );

        let mut input = ContactSynthInput::new(
            ContactArchetype::HandBodyWrap,
            hand_tf,
            SurfaceWrapTarget::BodyVolume(&partner),
        );
        input.hand_side = Some(HandSide::Right);
        input.target_part_name = Some("chest");
        input.pressure = 0.85;

        let out = synthesize_body_contact(&input, None);
        assert_eq!(out.bone_overrides.len(), 15, "5 fingers x 3 phalanges");
        assert!(out.bone_overrides.iter().all(|ov| ov.local_scale.is_none()));
        assert!(out.fingers_in_contact >= 3);
        assert!(
            !out.surface_contacts.is_empty(),
            "must emit palm/finger SurfaceContactIntent"
        );
        assert!(out.contact_confidence > 0.5);
        for intent in &out.surface_contacts {
            assert_eq!(intent.region_mask, DEFORM_REGION_TORSO_CHEST);
            assert!(intent.indent_depth_m <= MAX_VERTEX_DISPLACEMENT_M);
        }
    }

    #[test]
    fn limb_capsule_wrap_wraps_arm_and_leg_with_zero_capsule_interpenetration() {
        let skel = SkeletonMetrics::preset_average();
        let src_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        let partner = make_partner_volume(Vec3::new(0.0, -0.36, 0.0), std::f32::consts::PI, skel);

        // 1. Arm wrapping around an explicit partner torso/waist capsule with zero squish (rigid clearance).
        let target_capsule = OrientedCapsule {
            start: [0.0, -0.34, 0.95],
            end: [0.0, -0.34, 1.48],
            radius: 0.145,
        };
        let mut arm_input = ContactSynthInput::new(
            ContactArchetype::LimbCapsuleWrap,
            TransformPod::from_glam(Vec3::new(0.06, -0.34, 1.25), Quat::IDENTITY),
            SurfaceWrapTarget::BodyVolume(&partner),
        );
        arm_input.source_limb = Some(LimbSlot::RightHand);
        arm_input.source_bones = &src_bones;
        arm_input.source_skeleton = Some(skel);
        arm_input.target_capsule_override = Some(target_capsule);
        arm_input.target_part_name = Some("chest");
        arm_input.max_squish_m = 0.0; // Strictly rigid zero interpenetration!
        arm_input.effector_radius_m = 0.045;

        let arm_out = synthesize_body_contact(&arm_input, None);
        assert_eq!(arm_out.bone_overrides.len(), 3);
        assert_eq!(arm_out.bone_overrides[0].bone_id, SKEL_R_UPPER_ARM);
        assert_eq!(arm_out.bone_overrides[1].bone_id, SKEL_R_FOREARM);
        assert_eq!(arm_out.bone_overrides[2].bone_id, SKEL_R_HAND);
        assert!(arm_out.bone_overrides.iter().all(|ov| ov.local_scale.is_none()));

        let joints = arm_out.solved_limb_joints.expect("limb joints");
        let forearm_r = (0.045 * 0.88_f32).max(0.014);
        let solved_forearm_cap = OrientedCapsule {
            start: joints[1],
            end: joints[2],
            radius: forearm_r,
        };
        let contact = capsule_vs_capsule(&solved_forearm_cap, &target_capsule);
        assert!(
            contact.signed_distance_m >= -1e-3,
            "forearm capsule interpenetrated target capsule: sd = {:.4} m ({:.2} mm)",
            contact.signed_distance_m,
            contact.penetration_mm
        );

        // 2. Leg wrapping around partner hip/thigh capsule with zero interpenetration.
        let leg_target_capsule = OrientedCapsule {
            start: [0.0, -0.34, 0.50],
            end: [0.0, -0.34, 0.96],
            radius: 0.12,
        };
        let mut leg_input = ContactSynthInput::new(
            ContactArchetype::LimbCapsuleWrap,
            TransformPod::from_glam(Vec3::new(-0.04, -0.34, 0.72), Quat::IDENTITY),
            SurfaceWrapTarget::BodyVolume(&partner),
        );
        leg_input.source_limb = Some(LimbSlot::LeftFoot);
        leg_input.source_bones = &src_bones;
        leg_input.source_skeleton = Some(skel);
        leg_input.target_capsule_override = Some(leg_target_capsule);
        leg_input.target_part_name = Some("pelvis");
        leg_input.max_squish_m = 0.0;
        leg_input.effector_radius_m = 0.055;

        let leg_out = synthesize_body_contact(&leg_input, None);
        assert_eq!(leg_out.bone_overrides.len(), 3);
        assert_eq!(leg_out.bone_overrides[0].bone_id, SKEL_L_THIGH);
        assert_eq!(leg_out.bone_overrides[1].bone_id, SKEL_L_CALF);
        assert_eq!(leg_out.bone_overrides[2].bone_id, SKEL_L_FOOT);
        assert!(leg_out.bone_overrides.iter().all(|ov| ov.local_scale.is_none()));

        let leg_joints = leg_out.solved_limb_joints.expect("leg joints");
        let calf_cap = OrientedCapsule {
            start: leg_joints[1],
            end: leg_joints[2],
            radius: (0.055 * 0.88_f32).max(0.014),
        };
        let leg_contact = capsule_vs_capsule(&calf_cap, &leg_target_capsule);
        assert!(
            leg_contact.signed_distance_m >= -1e-3,
            "calf capsule interpenetrated target capsule: sd = {:.4} m",
            leg_contact.signed_distance_m
        );
        assert_eq!(
            leg_out.surface_contacts.first().map(|c| c.region_mask),
            Some(DEFORM_REGION_PELVIS_LOWER)
        );

        // 3. Compliant squish wrap (`limb_radius + target_radius - squish_m`) emits bounded indent
        //    and respects effective compliant clearance with zero rigid over-penetration.
        arm_input.max_squish_m = 0.012;
        arm_input.pressure = 0.85;
        let squish_out = synthesize_body_contact(&arm_input, None);
        assert!(
            squish_out
                .surface_contacts
                .first()
                .is_some_and(|c| c.indent_depth_m > 0.002 && c.indent_depth_m <= MAX_VERTEX_DISPLACEMENT_M),
            "compliant wrap should emit bounded positive surface indentation"
        );
        let squish_joints = squish_out.solved_limb_joints.expect("squish joints");
        let squish_forearm = OrientedCapsule {
            start: squish_joints[1],
            end: squish_joints[2],
            radius: (forearm_r - 0.85 * 0.012).max(0.0),
        };
        assert!(
            capsule_vs_capsule(&squish_forearm, &target_capsule).signed_distance_m >= -1e-3,
            "compliant forearm must respect limb_radius + target_radius - squish_m"
        );
    }

    #[test]
    fn surface_press_and_slide_emit_bounded_lugre_drag_and_tier2_deform_primitives() {
        let grid = LocalSdfGrid::bake_from_fn(
            [20, 20, 20],
            12.0,
            [-0.18, -0.18, -0.18],
            1,
            |p| p.z, // flat plane z = 0 with outward normal +Z
        )
        .unwrap();

        let mut fric = LuGreFrictionState::default();
        let mut last_slide = ContactSynthOutput::default();

        // Stroke smoothly along +X across 25 frames at 60 Hz.
        for step in 0..25 {
            let x = -0.05 + step as f32 * 0.003;
            let mut slide_in = ContactSynthInput::new(
                ContactArchetype::SurfaceSlide,
                TransformPod::from_glam(Vec3::new(x, 0.0, -0.004), Quat::IDENTITY),
                SurfaceWrapTarget::LocalSdf {
                    grid: &grid,
                    bone_world: TransformPod::IDENTITY,
                    parent_scale: 1.0,
                },
            );
            slide_in.pressure = 0.80;
            slide_in.max_squish_m = 0.012;
            slide_in.target_part_name = Some("chest");
            slide_in.dt = 1.0 / 60.0;

            synthesize_body_contact_into(&slide_in, Some(&mut fric), &mut last_slide);
        }

        assert_eq!(last_slide.surface_contacts.len(), 1);
        let intent = last_slide.surface_contacts[0];
        assert!(intent.indent_depth_m > 0.004 && intent.indent_depth_m <= MAX_VERTEX_DISPLACEMENT_M);
        // Moving along +X drags target skin along +X!
        assert!(
            intent.tangential_drag_m[0] > 0.001,
            "expected positive +X skin drag during +X slide, got {:?}",
            intent.tangential_drag_m
        );
        assert!(intent.friction_force_norm > 0.0);

        // Emit directly into Tier 2 ActorDeformBuffer and verify Indent + SurfaceDrag evaluate cleanly.
        let mut deform_buf = ActorDeformBuffer::with_default_capacity();
        let slot = deform_buf
            .register_actor(EntityHandle::new(2, 1), 0)
            .unwrap();
        let emitted = intent.emit_deform_fields(&mut deform_buf, slot, DeformTierCoverage::vanilla());
        assert_eq!(emitted, 2, "must emit both Indent and SurfaceDrag");
        let prims: Vec<_> = deform_buf.iter_primitives_for_slot(slot).copied().collect();
        assert_eq!(prims[0].primitive_kind(), DeformPrimitiveKind::Indent);
        assert_eq!(prims[1].primitive_kind(), DeformPrimitiveKind::SurfaceDrag);

        let pt = Vec3::from_array(intent.point_world);
        let nrm = Vec3::from_array(intent.normal_world);
        let (deformed_pos, _) = evaluate_deform_vertex_cpu(pt, nrm, &prims);
        let disp = deformed_pos - pt;
        assert!(disp.z < -0.001, "Indent must depress along -Z, got {disp:?}");
        assert!(disp.x > 0.0005, "SurfaceDrag must pull along +X, got {disp:?}");

        // Verify SurfacePress emphasizes normal indentation with damped tangential drag.
        let mut press_in = ContactSynthInput::new(
            ContactArchetype::SurfacePress,
            TransformPod::from_glam(Vec3::new(0.025, 0.0, -0.006), Quat::IDENTITY),
            SurfaceWrapTarget::LocalSdf {
                grid: &grid,
                bone_world: TransformPod::IDENTITY,
                parent_scale: 1.0,
            },
        );
        press_in.pressure = 0.90;
        press_in.source_bone_id = Some(SKEL_L_HAND);
        let press_out = synthesize_body_contact(&press_in, Some(&mut fric));
        assert_eq!(press_out.surface_contacts.len(), 1);
        assert!(press_out.surface_contacts[0].indent_depth_m > 0.005);
        assert!(press_out.bone_overrides.iter().all(|ov| ov.local_scale.is_none()));
    }

    #[test]
    fn orifice_seal_aligns_seal_normal_and_emits_perimeter_compliance() {
        let partner = make_partner_volume(Vec3::ZERO, 0.0, SkeletonMetrics::preset_average());
        // Target opening faces +Y (rotated 180 deg around Z from canonical -Y forward).
        let opening_tf = TransformPod::from_glam(
            Vec3::new(0.0, 0.12, 1.55),
            Quat::from_rotation_z(std::f32::consts::PI),
        );
        // Approaching head is pitched 35 deg off-axis initially.
        let head_tf = TransformPod::from_glam(
            Vec3::new(0.0, 0.16, 1.56),
            Quat::from_rotation_x(35.0_f32.to_radians()),
        );

        let mut input = ContactSynthInput::new(
            ContactArchetype::OrificeSeal,
            head_tf,
            SurfaceWrapTarget::BodyVolume(&partner),
        );
        input.source_bone_id = Some(SKEL_HEAD);
        input.effector_parent_rot_world = Some(Quat::IDENTITY);
        input.target_opening_world = Some(opening_tf);
        input.opening_radii_m = [0.028, 0.018];
        input.pressure = 0.90;
        input.target_part_name = Some("head");

        let out = synthesize_body_contact(&input, None);
        assert_eq!(out.bone_overrides.len(), 1);
        assert_eq!(out.bone_overrides[0].bone_id, SKEL_HEAD);
        assert_eq!(out.bone_overrides[0].local_scale, None);
        assert_eq!(out.surface_contacts.len(), 4, "4 elliptical perimeter compliance points");

        let solved = out.solved_effector_world.expect("solved seal");
        let solved_fwd = (solved.rotation_quat() * Vec3::NEG_Y).normalize();
        let open_normal = (opening_tf.rotation_quat() * Vec3::NEG_Y).normalize();
        // Mouth forward (-Y) must align closely against -open_normal.
        let cos_err = solved_fwd.dot(-open_normal);
        assert!(
            cos_err > 0.95,
            "OrificeSeal must align face normal opposite opening normal, got dot={cos_err:.4}"
        );
        assert!(out.contact_confidence > 0.75);
    }

    #[test]
    fn contact_synth_is_deterministic_and_within_latency_budget() {
        let skel = SkeletonMetrics::preset_average();
        let src_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        let partner = make_partner_volume(Vec3::new(0.0, -0.36, 0.0), std::f32::consts::PI, skel);
        let cap = OrientedCapsule {
            start: [0.0, -0.34, 0.95],
            end: [0.0, -0.34, 1.48],
            radius: 0.14,
        };
        let mut input = ContactSynthInput::new(
            ContactArchetype::LimbCapsuleWrap,
            TransformPod::from_glam(Vec3::new(0.05, -0.34, 1.25), Quat::IDENTITY),
            SurfaceWrapTarget::BodyVolume(&partner),
        );
        input.source_limb = Some(LimbSlot::RightHand);
        input.source_bones = &src_bones;
        input.source_skeleton = Some(skel);
        input.target_capsule_override = Some(cap);

        let a = synthesize_body_contact(&input, None);
        let b = synthesize_body_contact(&input, None);
        assert_eq!(a, b, "synthesis must be 100% deterministic");

        let mut scratch = ContactSynthOutput::default();
        let iters = 200usize;
        let t0 = Instant::now();
        for _ in 0..iters {
            synthesize_body_contact_into(&input, None, &mut scratch);
        }
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let budget_ms = if cfg!(debug_assertions) { 2.5 } else { 0.15 };
        assert!(
            avg_ms < budget_ms,
            "contact_synth exceeded latency budget ({budget_ms} ms): avg = {avg_ms:.4} ms"
        );
    }
}
