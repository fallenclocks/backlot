use std::collections::BTreeMap;

use backlot_bridge::{
    bones::{
        SKEL_HEAD, SKEL_L_CALF, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND, SKEL_L_THIGH,
        SKEL_L_UPPER_ARM, SKEL_NECK_1, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_FOOT, SKEL_R_FOREARM,
        SKEL_R_HAND, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2,
        SKEL_SPINE3,
    },
    EntityHandle, LimbSlot, SkeletonMetrics, TransformPod,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    body_profile::{
        DirectionalBodyMetricsMm, GarmentRefitMode, GarmentRefitParams, ResolvedBodyProfile,
    },
    garment::{GarmentRegistry, GarmentSlot, GarmentState},
    ik::solve_two_bone_ik,
    local_sdf::LocalSdfGrid,
    manifest::{ContactProfileSpec, ContactRuleMode, ContactRuleSpec, NodeSpec},
    pose_eval::ActorRigPose,
    snapshot::ManifestSnapshot,
};

/// Canonical body-proxy part names exposed by [`ActorBodyVolume`] (3 torso + 4 breast/glute
/// ellipsoids + 14 head/neck/limb/hand/foot capsules).
pub const CANONICAL_BODY_PROXY_PARTS: [&str; 21] = [
    "pelvis",
    "belly",
    "chest",
    "l_breast",
    "r_breast",
    "l_glute",
    "r_glute",
    "head",
    "neck",
    "l_upper_arm",
    "l_forearm",
    "l_hand",
    "r_upper_arm",
    "r_forearm",
    "r_hand",
    "l_thigh",
    "l_calf",
    "l_foot",
    "r_thigh",
    "r_calf",
    "r_foot",
];

/// Returns `true` if `part` is a canonical body-proxy name or `"*"` wildcard.
pub fn is_valid_contact_part(part: &str) -> bool {
    part == "*" || CANONICAL_BODY_PROXY_PARTS.contains(&part)
}

/// Map a [`LimbSlot`] to its canonical `(end_part, lower_limb_part)` body-proxy names.
pub const fn limb_part_names(limb: LimbSlot) -> (&'static str, &'static str) {
    match limb {
        LimbSlot::LeftHand => ("l_hand", "l_forearm"),
        LimbSlot::RightHand => ("r_hand", "r_forearm"),
        LimbSlot::LeftFoot => ("l_foot", "l_calf"),
        LimbSlot::RightFoot => ("r_foot", "r_calf"),
    }
}

/// Map a canonical (or recognized extra) skeleton bone name to matching body-proxy part names (primary region first).
pub fn target_bone_to_proxy_parts(bone_name: Option<&str>) -> &'static [&'static str] {
    match bone_name {
        Some("SKEL_Head") => &["head"],
        Some("SKEL_Neck_1") => &["neck", "head"],
        Some(b) if b.starts_with("FACIAL_") => &["head"],
        Some("SKEL_Spine3" | "SKEL_Spine2" | "SKEL_L_Clavicle" | "SKEL_R_Clavicle") => {
            &["chest", "belly"]
        }
        Some("SKEL_Spine0" | "SKEL_Spine1") => &["belly", "chest"],
        Some("SKEL_Pelvis") => &["pelvis"],
        Some("AUX_chest_L" | "@role:aux.chest_l") => &["l_breast", "chest"],
        Some("AUX_chest_R" | "@role:aux.chest_r") => &["r_breast", "chest"],
        Some("AUX_glute_L" | "@role:aux.glute_l") => &["l_glute", "pelvis"],
        Some("AUX_glute_R" | "@role:aux.glute_r") => &["r_glute", "pelvis"],
        Some("SKEL_L_UpperArm") => &["l_upper_arm", "chest"],
        Some("SKEL_L_Forearm") => &["l_forearm"],
        Some("SKEL_L_Hand") => &["l_hand"],
        Some(b) if b.starts_with("SKEL_L_Finger") => &["l_hand"],
        Some("SKEL_R_UpperArm") => &["r_upper_arm", "chest"],
        Some("SKEL_R_Forearm") => &["r_forearm"],
        Some("SKEL_R_Hand") => &["r_hand"],
        Some(b) if b.starts_with("SKEL_R_Finger") => &["r_hand"],
        Some("SKEL_L_Thigh") => &["l_thigh"],
        Some("SKEL_L_Calf") => &["l_calf"],
        Some("SKEL_L_Foot") => &["l_foot"],
        Some("SKEL_R_Thigh") => &["r_thigh"],
        Some("SKEL_R_Calf") => &["r_calf"],
        Some("SKEL_R_Foot") => &["r_foot"],
        _ => &["chest", "belly"],
    }
}

fn canonical_proxy_part_slice(part: &str) -> Option<&'static [&'static str]> {
    match part {
        "pelvis" => Some(&["pelvis"]),
        "belly" => Some(&["belly"]),
        "chest" => Some(&["chest"]),
        "l_breast" => Some(&["l_breast"]),
        "r_breast" => Some(&["r_breast"]),
        "l_glute" => Some(&["l_glute"]),
        "r_glute" => Some(&["r_glute"]),
        "head" => Some(&["head"]),
        "neck" => Some(&["neck"]),
        "l_upper_arm" => Some(&["l_upper_arm"]),
        "l_forearm" => Some(&["l_forearm"]),
        "l_hand" => Some(&["l_hand"]),
        "r_upper_arm" => Some(&["r_upper_arm"]),
        "r_forearm" => Some(&["r_forearm"]),
        "r_hand" => Some(&["r_hand"]),
        "l_thigh" => Some(&["l_thigh"]),
        "l_calf" => Some(&["l_calf"]),
        "l_foot" => Some(&["l_foot"]),
        "r_thigh" => Some(&["r_thigh"]),
        "r_calf" => Some(&["r_calf"]),
        "r_foot" => Some(&["r_foot"]),
        _ => None,
    }
}

/// Resolve a bone name or `[sockets.<name>]` reference into candidate canonical body-proxy part names.
///
/// Prefers `SocketSpec::proxy_part` when declared on a resolved socket, falling back to
/// `target_bone_to_proxy_parts(&socket.parent_bone)` or `target_bone_to_proxy_parts(bone_or_socket)`.
pub fn target_bone_or_socket_to_proxy_parts(
    bone_or_socket: Option<&str>,
    pack_id: &str,
    snapshot: Option<&ManifestSnapshot>,
) -> &'static [&'static str] {
    target_bone_or_socket_to_proxy_parts_for_actor(bone_or_socket, pack_id, snapshot, None)
}

/// Actor-scoped variant of [`target_bone_or_socket_to_proxy_parts`] honoring `actor_profile` socket overrides.
pub fn target_bone_or_socket_to_proxy_parts_for_actor(
    bone_or_socket: Option<&str>,
    pack_id: &str,
    snapshot: Option<&ManifestSnapshot>,
    actor_profile: Option<&ResolvedBodyProfile>,
) -> &'static [&'static str] {
    if let (Some(name), Some(snap)) = (bone_or_socket, snapshot) {
        if let Some(socket) = snap.resolve_socket_for_actor(pack_id, name, actor_profile) {
            if let Some(slice) = socket.proxy_part.as_deref().and_then(canonical_proxy_part_slice) {
                return slice;
            }
            return target_bone_to_proxy_parts(Some(&socket.parent_bone));
        }
    }
    target_bone_to_proxy_parts(bone_or_socket)
}

/// World-space swept-sphere capsule volume (`start` to `end` with `radius` in meters).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OrientedCapsule {
    pub start: [f32; 3],
    pub end: [f32; 3],
    pub radius: f32,
}

pub(crate) fn foot_capsule(ankle: Vec3, rotation: Quat, heel_m: f32) -> OrientedCapsule {
    OrientedCapsule {
        start: (ankle + rotation * Vec3::new(0.0, 0.02, 0.0)).to_array(),
        end: (ankle + rotation * Vec3::new(0.0, -0.16, 0.0)).to_array(),
        radius: heel_m.clamp(0.015, 0.045),
    }
}

impl Default for OrientedCapsule {
    fn default() -> Self {
        Self {
            start: [0.0; 3],
            end: [0.0; 3],
            radius: 0.01,
        }
    }
}

/// World-space oriented anisotropic ellipsoid volume (`center`, `[x, y, z, w]` `rotation`, and
/// semi-axes `radii = [rx, ry, rz]` in meters).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OrientedEllipsoid {
    pub center: [f32; 3],
    pub rotation: [f32; 4],
    pub radii: [f32; 3],
}

impl Default for OrientedEllipsoid {
    fn default() -> Self {
        Self {
            center: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            radii: [0.01; 3],
        }
    }
}

/// Exact proximity/penetration contact result between two 3D body proxy volumes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VolumePairContact {
    /// Signed surface distance in meters (`< 0.0` when overlapping, `> 0.0` when separated).
    pub signed_distance_m: f32,
    /// Penetration depth in millimeters (`> 0.0` when overlapping, `0.0` otherwise).
    pub penetration_mm: f32,
    /// Surface witness point on volume A in world space.
    pub witness_a: [f32; 3],
    /// Surface witness point on volume B in world space.
    pub witness_b: [f32; 3],
    /// Unit contact normal pointing from volume B toward volume A.
    pub normal: [f32; 3],
}

/// Complete watertight multi-volume body proxy representation for an actor rig pose
/// (3 asymmetric torso ellipsoids + head/limb/hand/foot capsules).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorBodyVolume {
    pub role: String,
    pub actor: EntityHandle,
    pub pelvis: OrientedEllipsoid,
    pub belly: OrientedEllipsoid,
    pub chest: OrientedEllipsoid,
    #[serde(default)]
    pub l_breast: OrientedEllipsoid,
    #[serde(default)]
    pub r_breast: OrientedEllipsoid,
    #[serde(default)]
    pub l_glute: OrientedEllipsoid,
    #[serde(default)]
    pub r_glute: OrientedEllipsoid,
    pub head: OrientedCapsule,
    #[serde(default)]
    pub neck: OrientedCapsule,
    pub l_upper_arm: OrientedCapsule,
    pub l_forearm: OrientedCapsule,
    pub l_hand: OrientedCapsule,
    pub r_upper_arm: OrientedCapsule,
    pub r_forearm: OrientedCapsule,
    pub r_hand: OrientedCapsule,
    pub l_thigh: OrientedCapsule,
    pub l_calf: OrientedCapsule,
    pub l_foot: OrientedCapsule,
    pub r_thigh: OrientedCapsule,
    pub r_calf: OrientedCapsule,
    pub r_foot: OrientedCapsule,
}

fn deserialize_f32_inf_on_null<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<f32>::deserialize(deserializer)?.unwrap_or(f32::INFINITY))
}

/// Intent-aware allowlist entry specifying expected contact between two actors' body regions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpectedContact {
    pub role_a: String,
    pub part_a: String,
    pub role_b: String,
    pub part_b: String,
    pub max_squish_mm: f32,
    #[serde(default)]
    pub allow_overlap: bool,
    pub reason: String,
}

/// Recorded body-volume overlap between two actors in world space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PenetrationSample {
    pub role_a: String,
    pub part_a: String,
    pub role_b: String,
    pub part_b: String,
    pub depth_mm: f32,
    pub witness_a: [f32; 3],
    pub witness_b: [f32; 3],
    pub midpoint: [f32; 3],
    pub normal: [f32; 3],
    pub expected: bool,
    #[serde(deserialize_with = "deserialize_f32_inf_on_null")]
    pub allowed_squish_mm: f32,
}

fn find_bone_tf(bones: &[(u16, TransformPod)], bone_id: u16, fallback: TransformPod) -> TransformPod {
    bones
        .iter()
        .find_map(|&(id, tf)| (id == bone_id).then_some(tf))
        .unwrap_or(fallback)
}

fn bone_pos_rot(bones: &[(u16, TransformPod)], bone_id: u16, fallback: TransformPod) -> (Vec3, Quat) {
    let tf = find_bone_tf(bones, bone_id, fallback);
    let p = tf.position_vec3();
    let pos = if p.is_finite() { p } else { Vec3::ZERO };
    (pos, tf.rotation_quat())
}

fn asymmetric_y_shift_m(skel: SkeletonMetrics, bone_name: &str) -> f32 {
    let ant = skel.region_anterior_mm(Some(bone_name)) as f32 / 1000.0;
    let post = skel.region_posterior_mm(Some(bone_name)) as f32 / 1000.0;
    // Canonical -Y is anterior (+Y is posterior): center is shifted toward -Y when ant > post.
    -(ant - post) * 0.5
}

fn spine_bone_fallback(root: TransformPod, skel: SkeletonMetrics, bone_id: u16) -> TransformPod {
    let pelvis_z = (skel.pelvis_height_mm as u32 + skel.heel_offset_mm as u32) as f32 / 1000.0;
    let shoulder_z =
        (skel.shoulder_height_mm as u32 + skel.heel_offset_mm as u32) as f32 / 1000.0;
    let span = (shoulder_z - pelvis_z).max(0.15);
    let z = match bone_id {
        SKEL_PELVIS => pelvis_z,
        SKEL_SPINE0 => pelvis_z + span * 0.20,
        SKEL_SPINE1 => pelvis_z + span * 0.45,
        SKEL_SPINE2 => pelvis_z + span * 0.70,
        SKEL_SPINE3 => shoulder_z,
        _ => 0.0,
    };
    let rot = root.rotation_quat();
    let pos = root.position_vec3() + rot * Vec3::new(0.0, 0.0, z);
    TransformPod::from_glam(pos, rot)
}

/// Build `[pelvis, belly, chest]` oriented ellipsoids directly from live `WorldSnapshot::bones_for`
/// and `SkeletonMetrics` without requiring a full [`ActorRigPose`].
pub fn build_actor_torso_ellipsoids(
    root: TransformPod,
    skel: SkeletonMetrics,
    bones: &[(u16, TransformPod)],
) -> [OrientedEllipsoid; 3] {
    let bone_or = |id: u16| -> (Vec3, Quat) {
        let fb = spine_bone_fallback(root, skel, id);
        bone_pos_rot(bones, id, fb)
    };
    let (p_pelvis, r_pelvis) = bone_or(SKEL_PELVIS);
    let (p_spine0, r_spine0) = bone_or(SKEL_SPINE0);
    let (p_spine1, r_spine1) = bone_or(SKEL_SPINE1);
    let (p_spine2, r_spine2) = bone_or(SKEL_SPINE2);
    let (p_spine3, r_spine3) = bone_or(SKEL_SPINE3);

    let pel_shift = asymmetric_y_shift_m(skel, "SKEL_Pelvis");
    let pel_rx = (skel.region_width_mm(Some("SKEL_Pelvis")) as f32 / 1000.0 * 0.5).max(0.05);
    let pel_ry = (skel.region_depth_mm(Some("SKEL_Pelvis")) as f32 / 1000.0 * 0.5).max(0.04);
    let pel_rz = ((p_spine0 - p_pelvis).length() * 0.78).clamp(0.08, 0.16);
    let pelvis = OrientedEllipsoid {
        center: (p_pelvis + r_pelvis * Vec3::new(0.0, pel_shift, 0.01)).to_array(),
        rotation: r_pelvis.to_array(),
        radii: [pel_rx, pel_ry, pel_rz],
    };

    let belly_rot = r_spine0.slerp(r_spine1, 0.5).normalize();
    let belly_shift = asymmetric_y_shift_m(skel, "SKEL_Spine1");
    let belly_rx = (skel.region_width_mm(Some("SKEL_Spine1")) as f32 / 1000.0 * 0.5).max(0.05);
    let belly_ry = (skel.region_depth_mm(Some("SKEL_Spine1")) as f32 / 1000.0 * 0.5).max(0.04);
    let belly_rz = ((p_spine2 - p_spine0).length() * 0.55).clamp(0.09, 0.18);
    let belly_mid = (p_spine0 + p_spine1) * 0.5;
    let belly = OrientedEllipsoid {
        center: (belly_mid + belly_rot * Vec3::new(0.0, belly_shift, 0.0)).to_array(),
        rotation: belly_rot.to_array(),
        radii: [belly_rx, belly_ry, belly_rz],
    };

    let chest_rot = r_spine2.slerp(r_spine3, 0.5).normalize();
    let chest_shift = asymmetric_y_shift_m(skel, "SKEL_Spine3");
    let chest_rx = (skel.region_width_mm(Some("SKEL_Spine3")) as f32 / 1000.0 * 0.5).max(0.05);
    let chest_ry = (skel.region_depth_mm(Some("SKEL_Spine3")) as f32 / 1000.0 * 0.5).max(0.04);
    let chest_rz = ((p_spine3 - p_spine2).length() * 1.15).clamp(0.12, 0.22);
    let chest_mid = p_spine2.lerp(p_spine3, 0.58);
    let chest = OrientedEllipsoid {
        center: (chest_mid + chest_rot * Vec3::new(0.0, chest_shift, 0.0)).to_array(),
        rotation: chest_rot.to_array(),
        radii: [chest_rx, chest_ry, chest_rz],
    };

    [pelvis, belly, chest]
}

/// Build `[pelvis, belly, chest]` oriented ellipsoids honoring exact directional anterior/posterior
/// millimeter measurements (`DirectionalBodyMetricsMm`), [`GarmentRefitParams`] compression/armor
/// multipliers, and active garment thicknesses.
pub fn build_actor_torso_ellipsoids_with_directional(
    root: TransformPod,
    skel: SkeletonMetrics,
    bones: &[(u16, TransformPod)],
    directional: DirectionalBodyMetricsMm,
    refit_params: GarmentRefitParams,
    torso_thickness_mm: f32,
    lower_thickness_mm: f32,
) -> [OrientedEllipsoid; 3] {
    let ant_mult = refit_params.effective_anterior_mult();
    let post_mult = refit_params.effective_posterior_mult();
    let width_mult = refit_params.effective_width_mult();
    let torso_pad = if torso_thickness_mm.is_finite() {
        torso_thickness_mm.max(0.0) / 1000.0
    } else {
        0.0
    };
    let lower_pad = if lower_thickness_mm.is_finite() {
        lower_thickness_mm.max(0.0) / 1000.0
    } else {
        0.0
    };

    let bone_or = |id: u16| -> (Vec3, Quat) {
        let fb = spine_bone_fallback(root, skel, id);
        bone_pos_rot(bones, id, fb)
    };
    let (p_pelvis, r_pelvis) = bone_or(SKEL_PELVIS);
    let (p_spine0, r_spine0) = bone_or(SKEL_SPINE0);
    let (p_spine1, r_spine1) = bone_or(SKEL_SPINE1);
    let (p_spine2, r_spine2) = bone_or(SKEL_SPINE2);
    let (p_spine3, r_spine3) = bone_or(SKEL_SPINE3);

    let make_dir = |ant_mm: u16, post_mm: u16, width_mm: u16, pad_m: f32| -> (f32, f32, f32) {
        let ant_m = (ant_mm as f32 / 1000.0) * ant_mult;
        let post_m = (post_mm as f32 / 1000.0) * post_mult;
        let rx = ((width_mm as f32 / 1000.0) * 0.5 * width_mult + pad_m).max(0.05);
        let ry = ((ant_m + post_m) * 0.5 + pad_m).max(0.04);
        let shift_y = -(ant_m - post_m) * 0.5;
        (shift_y, rx, ry)
    };

    let (pel_shift, pel_rx, pel_ry) = make_dir(
        directional.pelvis_anterior_mm,
        directional.pelvis_posterior_mm,
        directional.hip_width_mm,
        lower_pad,
    );
    let pel_rz = ((p_spine0 - p_pelvis).length() * 0.78).clamp(0.08, 0.16) + lower_pad;
    let pelvis = OrientedEllipsoid {
        center: (p_pelvis + r_pelvis * Vec3::new(0.0, pel_shift, 0.01)).to_array(),
        rotation: r_pelvis.to_array(),
        radii: [pel_rx, pel_ry, pel_rz],
    };

    let belly_rot = r_spine0.slerp(r_spine1, 0.5).normalize();
    let (belly_shift, belly_rx, belly_ry) = make_dir(
        directional.belly_anterior_mm,
        directional.belly_posterior_mm,
        directional.waist_width_mm,
        torso_pad,
    );
    let belly_rz = ((p_spine2 - p_spine0).length() * 0.55).clamp(0.09, 0.18) + torso_pad;
    let belly_mid = (p_spine0 + p_spine1) * 0.5;
    let belly = OrientedEllipsoid {
        center: (belly_mid + belly_rot * Vec3::new(0.0, belly_shift, 0.0)).to_array(),
        rotation: belly_rot.to_array(),
        radii: [belly_rx, belly_ry, belly_rz],
    };

    let chest_rot = r_spine2.slerp(r_spine3, 0.5).normalize();
    let (chest_shift, chest_rx, chest_ry) = make_dir(
        directional.chest_anterior_mm,
        directional.chest_posterior_mm,
        directional.chest_width_mm,
        torso_pad,
    );
    let chest_rz = ((p_spine3 - p_spine2).length() * 1.15).clamp(0.12, 0.22) + torso_pad;
    let chest_mid = p_spine2.lerp(p_spine3, 0.58);
    let chest = OrientedEllipsoid {
        center: (chest_mid + chest_rot * Vec3::new(0.0, chest_shift, 0.0)).to_array(),
        rotation: chest_rot.to_array(),
        radii: [chest_rx, chest_ry, chest_rz],
    };

    [pelvis, belly, chest]
}

/// Resolve an actor-scoped watertight [`ActorBodyVolume`] honoring:
/// - `profile`'s directional anterior/posterior/width/limb metrics (`DirectionalBodyMetricsMm`),
/// - `refit_mode` (`GarmentRefitMode` radial compression/armor scaling), and
/// - real active garment thicknesses per body region from `garment_states`.
///
/// Two actors with different `body_profile.toml` profiles in the same paired scene resolve
/// completely independent volumes with zero shared-state clobbering.
pub fn resolve_body_volume_for_actor(
    rig: &ActorRigPose,
    fallback_skel: SkeletonMetrics,
    profile: Option<&ResolvedBodyProfile>,
    refit_mode: GarmentRefitMode,
    garment_states: Option<&BTreeMap<GarmentSlot, (GarmentState, f32)>>,
) -> ActorBodyVolume {
    let skel = profile.map_or(fallback_skel, |p| p.effective_metrics);
    let directional = profile.map_or_else(
        || DirectionalBodyMetricsMm::from_skeleton_metrics(fallback_skel),
        |p| p.directional_mm,
    );
    let refit_params = profile.map_or_else(
        || refit_mode.default_params(),
        |p| p.effective_refit(refit_mode),
    );
    let (torso_mm, lower_mm, limb_mm) = if let Some(states) = garment_states {
        (
            GarmentRegistry::active_thickness_mm_for_part(states, "chest"),
            GarmentRegistry::active_thickness_mm_for_part(states, "pelvis"),
            GarmentRegistry::active_thickness_mm_for_part(states, "l_forearm"),
        )
    } else {
        (0.0, 0.0, 0.0)
    };

    let mut vol = ActorBodyVolume::from_rig_pose_with_garment_thickness(
        rig, skel, torso_mm, lower_mm, limb_mm,
    );
    let [pelvis, belly, chest] = build_actor_torso_ellipsoids_with_directional(
        rig.root,
        skel,
        &rig.bones,
        directional,
        refit_params,
        torso_mm,
        lower_mm,
    );
    vol.pelvis = pelvis;
    vol.belly = belly;
    vol.chest = chest;

    // Apply directional arm/thigh radii + refit radial scale cleanly to limbs.
    let rad_scale = refit_params.sanitized().radial_scale;
    let limb_pad = if limb_mm.is_finite() {
        limb_mm.max(0.0) / 1000.0
    } else {
        0.0
    };
    let lower_pad = if lower_mm.is_finite() {
        lower_mm.max(0.0) / 1000.0
    } else {
        0.0
    };
    let arm_r = ((directional.arm_radius_mm as f32 / 1000.0) * rad_scale).max(0.020) + limb_pad;
    let forearm_r = (arm_r * 0.84).max(0.018);
    let thigh_r =
        ((directional.thigh_radius_mm as f32 / 1000.0) * rad_scale).max(0.030) + lower_pad;
    let calf_r = (thigh_r * 0.78).max(0.024);

    vol.l_upper_arm.radius = arm_r;
    vol.r_upper_arm.radius = arm_r;
    vol.l_forearm.radius = forearm_r;
    vol.r_forearm.radius = forearm_r;
    vol.l_thigh.radius = thigh_r;
    vol.r_thigh.radius = thigh_r;
    vol.l_calf.radius = calf_r;
    vol.r_calf.radius = calf_r;

    vol
}

/// 2-iteration lower-limb (`mid -> end`) capsule push-out around partner torso ellipsoids
/// (`[pelvis, belly, chest]`). Keeps `pole` finite and non-collinear with `upper -> target`.
pub fn push_limb_pole_out_of_torso(
    upper_world: Vec3,
    target_world: Vec3,
    initial_pole_world: Vec3,
    upper_len: f32,
    lower_len: f32,
    limb_radius_m: f32,
    partner_ellipsoids: &[OrientedEllipsoid; 3],
) -> Vec3 {
    if !initial_pole_world.is_finite() {
        return Vec3::ZERO;
    }
    if !upper_world.is_finite()
        || !target_world.is_finite()
        || !upper_len.is_finite()
        || !lower_len.is_finite()
        || upper_len <= 1e-4
        || lower_len <= 1e-4
    {
        return initial_pole_world;
    }
    let radius = if limb_radius_m.is_finite() {
        limb_radius_m.max(0.0)
    } else {
        0.0
    };
    let limb_vec = target_world - upper_world;
    let limb_len_sq = limb_vec.length_squared();
    let limb_dir = (limb_len_sq > 1e-8).then(|| limb_vec / limb_len_sq.sqrt());

    let mut pole = initial_pole_world;
    for _ in 0..2 {
        let ik = solve_two_bone_ik(upper_world, target_world, pole, upper_len, lower_len);
        let lower_cap = OrientedCapsule {
            start: ik.mid_joint,
            end: ik.end_effector,
            radius,
        };
        let mut deepest: Option<VolumePairContact> = None;
        for ell in partner_ellipsoids {
            let contact = capsule_vs_ellipsoid(&lower_cap, ell);
            if contact.signed_distance_m.is_finite()
                && contact.signed_distance_m < 0.0
                && deepest.is_none_or(|d| contact.signed_distance_m < d.signed_distance_m)
            {
                deepest = Some(contact);
            }
        }
        let Some(best) = deepest else {
            break;
        };
        let normal = Vec3::from_array(best.normal);
        let push = normal * (-best.signed_distance_m + 0.018);
        let cand = pole + push;
        if !cand.is_finite() {
            continue;
        }
        let non_collinear = if let Some(dir) = limb_dir {
            let to_pole = cand - upper_world;
            let proj = to_pole - dir * to_pole.dot(dir);
            proj.is_finite() && proj.length_squared() > 1e-5
        } else {
            true
        };
        if non_collinear {
            pole = cand;
        }
    }
    pole
}

impl ActorBodyVolume {
    /// Build watertight body proxy volumes from an evaluated [`ActorRigPose`] and [`SkeletonMetrics`],
    /// incorporating asymmetric anterior/posterior spine placement (`region_anterior_mm` vs
    /// `region_posterior_mm`) so heavy bellies and muscular chests project accurately forward.
    pub fn from_rig_pose(pose: &ActorRigPose, skel: SkeletonMetrics) -> Self {
        Self::from_rig_pose_with_garment_thickness(pose, skel, 0.0, 0.0, 0.0)
    }

    /// Build watertight body proxy volumes from an evaluated [`ActorRigPose`] and [`SkeletonMetrics`],
    /// inflated by active garment thickness (in millimeters) on the torso, lower body, and upper limbs.
    pub fn from_rig_pose_with_garment_thickness(
        rig: &ActorRigPose,
        skel: SkeletonMetrics,
        torso_thickness_mm: f32,
        lower_thickness_mm: f32,
        limb_thickness_mm: f32,
    ) -> Self {
        let torso_pad_m = if torso_thickness_mm.is_finite() {
            torso_thickness_mm.max(0.0) / 1000.0
        } else {
            0.0
        };
        let lower_pad_m = if lower_thickness_mm.is_finite() {
            lower_thickness_mm.max(0.0) / 1000.0
        } else {
            0.0
        };
        let limb_pad_m = if limb_thickness_mm.is_finite() {
            limb_thickness_mm.max(0.0) / 1000.0
        } else {
            0.0
        };

        let fb = rig.root;
        let (p_spine3, _) = bone_pos_rot(&rig.bones, SKEL_SPINE3, fb);
        let (p_neck, _) = bone_pos_rot(&rig.bones, SKEL_NECK_1, fb);
        let (p_head, r_head) = bone_pos_rot(&rig.bones, SKEL_HEAD, fb);

        let (p_l_uarm, _) = bone_pos_rot(&rig.bones, SKEL_L_UPPER_ARM, fb);
        let (p_l_farm, _) = bone_pos_rot(&rig.bones, SKEL_L_FOREARM, fb);
        let (p_l_hand, r_l_hand) = bone_pos_rot(&rig.bones, SKEL_L_HAND, fb);

        let (p_r_uarm, _) = bone_pos_rot(&rig.bones, SKEL_R_UPPER_ARM, fb);
        let (p_r_farm, _) = bone_pos_rot(&rig.bones, SKEL_R_FOREARM, fb);
        let (p_r_hand, r_r_hand) = bone_pos_rot(&rig.bones, SKEL_R_HAND, fb);

        let (p_l_thigh, _) = bone_pos_rot(&rig.bones, SKEL_L_THIGH, fb);
        let (p_l_calf, _) = bone_pos_rot(&rig.bones, SKEL_L_CALF, fb);
        let (p_l_foot, r_l_foot) = bone_pos_rot(&rig.bones, SKEL_L_FOOT, fb);

        let (p_r_thigh, _) = bone_pos_rot(&rig.bones, SKEL_R_THIGH, fb);
        let (p_r_calf, _) = bone_pos_rot(&rig.bones, SKEL_R_CALF, fb);
        let (p_r_foot, r_r_foot) = bone_pos_rot(&rig.bones, SKEL_R_FOOT, fb);

        let [mut pelvis, mut belly, mut chest] =
            build_actor_torso_ellipsoids(rig.root, skel, &rig.bones);
        if lower_pad_m > 0.0 {
            pelvis.radii[0] += lower_pad_m;
            pelvis.radii[1] += lower_pad_m;
            pelvis.radii[2] += lower_pad_m;
        }
        if torso_pad_m > 0.0 {
            belly.radii[0] += torso_pad_m;
            belly.radii[1] += torso_pad_m;
            belly.radii[2] += torso_pad_m;
            chest.radii[0] += torso_pad_m;
            chest.radii[1] += torso_pad_m;
            chest.radii[2] += torso_pad_m;
        }

        // Limb radii derived from SkeletonMetrics + active garment padding.
        let arm_r = (skel.effective_arm_radius_mm() as f32 / 1000.0).max(0.020) + limb_pad_m;
        let forearm_r = (arm_r * 0.84).max(0.018);
        let hand_r = ((skel.effective_arm_radius_mm() as f32 / 1000.0).max(0.020) * 0.72).max(0.016);
        let thigh_r = (skel.effective_thigh_radius_mm() as f32 / 1000.0).max(0.030) + lower_pad_m;
        let calf_r = (thigh_r * 0.78).max(0.024);
        let heel_m = skel.heel_offset_mm as f32 / 1000.0;
        let l_foot = foot_capsule(p_l_foot, r_l_foot, heel_m);
        let r_foot = foot_capsule(p_r_foot, r_r_foot, heel_m);
        let foot_r = l_foot.radius;

        let head = OrientedCapsule {
            start: (p_neck + (p_head - p_neck) * 0.25).to_array(),
            end: (p_head + r_head * Vec3::new(0.0, 0.0, 0.08)).to_array(),
            radius: 0.095,
        };
        let neck_r = (arm_r * 1.15).clamp(0.045, 0.075);
        let neck = OrientedCapsule {
            start: p_spine3.to_array(),
            end: p_neck.to_array(),
            radius: neck_r,
        };

        // Dedicated anatomical breast & glute soft-tissue ellipsoids derived from directional
        // chest/pelvis metrics and nested cleanly along the anterior chest (-Y) and posterior
        // pelvis (+Y) envelopes so hand/torso contacts can target them individually.
        let chest_q = Quat::from_xyzw(
            chest.rotation[0],
            chest.rotation[1],
            chest.rotation[2],
            chest.rotation[3],
        )
        .normalize();
        let chest_center = Vec3::from_array(chest.center);
        let breast_rx = (chest.radii[0] * 0.44).clamp(0.045, 0.11);
        let breast_ry = (chest.radii[1] * 0.42).clamp(0.035, 0.10);
        let breast_rz = (chest.radii[2] * 0.48).clamp(0.045, 0.10);
        let breast_x_off = (chest.radii[0] * 0.46).clamp(0.06, 0.12);
        let breast_y_off = -(chest.radii[1] - breast_ry).max(0.02);
        let l_breast = OrientedEllipsoid {
            center: (chest_center + chest_q * Vec3::new(breast_x_off, breast_y_off, -0.015))
                .to_array(),
            rotation: chest.rotation,
            radii: [breast_rx, breast_ry, breast_rz],
        };
        let r_breast = OrientedEllipsoid {
            center: (chest_center + chest_q * Vec3::new(-breast_x_off, breast_y_off, -0.015))
                .to_array(),
            rotation: chest.rotation,
            radii: [breast_rx, breast_ry, breast_rz],
        };

        let pelvis_q = Quat::from_xyzw(
            pelvis.rotation[0],
            pelvis.rotation[1],
            pelvis.rotation[2],
            pelvis.rotation[3],
        )
        .normalize();
        let pelvis_center = Vec3::from_array(pelvis.center);
        let glute_rx = (pelvis.radii[0] * 0.48).clamp(0.06, 0.13);
        let glute_ry = (pelvis.radii[1] * 0.48).clamp(0.045, 0.12);
        let glute_rz = (pelvis.radii[2] * 0.65).clamp(0.06, 0.13);
        let glute_x_off = (pelvis.radii[0] * 0.46).clamp(0.065, 0.13);
        let glute_y_off = (pelvis.radii[1] - glute_ry).max(0.02);
        let l_glute = OrientedEllipsoid {
            center: (pelvis_center + pelvis_q * Vec3::new(glute_x_off, glute_y_off, -0.02))
                .to_array(),
            rotation: pelvis.rotation,
            radii: [glute_rx, glute_ry, glute_rz],
        };
        let r_glute = OrientedEllipsoid {
            center: (pelvis_center + pelvis_q * Vec3::new(-glute_x_off, glute_y_off, -0.02))
                .to_array(),
            rotation: pelvis.rotation,
            radii: [glute_rx, glute_ry, glute_rz],
        };

        let make_hand = |p_farm: Vec3, p_hand: Vec3, r_hand: Quat| -> OrientedCapsule {
            let dir = (p_hand - p_farm).normalize_or(r_hand * Vec3::NEG_Z);
            OrientedCapsule {
                start: p_hand.to_array(),
                end: (p_hand + dir * 0.035).to_array(),
                radius: hand_r,
            }
        };

        let make_calf = |p_calf: Vec3, p_foot: Vec3| -> OrientedCapsule {
            let delta = p_calf - p_foot;
            let len = delta.length();
            let up_dir = if len > 1e-6 { delta / len } else { Vec3::Z };
            // Continuously taper the calf capsule endpoint away from the narrow ankle across the
            // entire standing -> crouching -> horizontal-kneeling range without a discontinuity
            // when `(p_calf.z - p_foot.z)` crosses `calf_r - foot_r`.
            let needed_dz = (calf_r - foot_r).max(0.0);
            let min_trim = needed_dz.min(len * 0.5);
            let max_trim = (len * 0.5).max(min_trim);
            let trim = if needed_dz <= 1e-6 || len <= 1e-6 {
                0.0
            } else if up_dir.z > 1e-4 {
                (needed_dz / up_dir.z).clamp(min_trim, max_trim)
            } else if up_dir.z >= -0.25 {
                let t = ((-up_dir.z) / 0.25).clamp(0.0, 1.0);
                let s = t * t * (3.0 - 2.0 * t);
                max_trim + (min_trim - max_trim) * s
            } else {
                min_trim
            };
            OrientedCapsule {
                start: p_calf.to_array(),
                end: (p_foot + up_dir * trim).to_array(),
                radius: calf_r,
            }
        };

        Self {
            role: rig.role.clone(),
            actor: rig.actor,
            pelvis,
            belly,
            chest,
            l_breast,
            r_breast,
            l_glute,
            r_glute,
            head,
            neck,
            l_upper_arm: OrientedCapsule {
                start: p_l_uarm.to_array(),
                end: p_l_farm.to_array(),
                radius: arm_r,
            },
            l_forearm: OrientedCapsule {
                start: p_l_farm.to_array(),
                end: p_l_hand.to_array(),
                radius: forearm_r,
            },
            l_hand: make_hand(p_l_farm, p_l_hand, r_l_hand),
            r_upper_arm: OrientedCapsule {
                start: p_r_uarm.to_array(),
                end: p_r_farm.to_array(),
                radius: arm_r,
            },
            r_forearm: OrientedCapsule {
                start: p_r_farm.to_array(),
                end: p_r_hand.to_array(),
                radius: forearm_r,
            },
            r_hand: make_hand(p_r_farm, p_r_hand, r_r_hand),
            l_thigh: OrientedCapsule {
                start: p_l_thigh.to_array(),
                end: p_l_calf.to_array(),
                radius: thigh_r,
            },
            l_calf: make_calf(p_l_calf, p_l_foot),
            l_foot,
            r_thigh: OrientedCapsule {
                start: p_r_thigh.to_array(),
                end: p_r_calf.to_array(),
                radius: thigh_r,
            },
            r_calf: make_calf(p_r_calf, p_r_foot),
            r_foot,
        }
    }

    /// Borrow all 3 core torso ellipsoids in canonical order.
    pub fn ellipsoids(&self) -> [(&'static str, &OrientedEllipsoid); 3] {
        [
            ("pelvis", &self.pelvis),
            ("belly", &self.belly),
            ("chest", &self.chest),
        ]
    }

    /// Borrow all 7 anatomical ellipsoids (3 torso + bilateral breasts & glutes).
    pub fn all_ellipsoids(&self) -> [(&'static str, &OrientedEllipsoid); 7] {
        [
            ("pelvis", &self.pelvis),
            ("belly", &self.belly),
            ("chest", &self.chest),
            ("l_breast", &self.l_breast),
            ("r_breast", &self.r_breast),
            ("l_glute", &self.l_glute),
            ("r_glute", &self.r_glute),
        ]
    }

    /// Borrow all 13 core head/limb/foot capsules in canonical order.
    pub fn capsules(&self) -> [(&'static str, &OrientedCapsule); 13] {
        [
            ("head", &self.head),
            ("l_upper_arm", &self.l_upper_arm),
            ("l_forearm", &self.l_forearm),
            ("l_hand", &self.l_hand),
            ("r_upper_arm", &self.r_upper_arm),
            ("r_forearm", &self.r_forearm),
            ("r_hand", &self.r_hand),
            ("l_thigh", &self.l_thigh),
            ("l_calf", &self.l_calf),
            ("l_foot", &self.l_foot),
            ("r_thigh", &self.r_thigh),
            ("r_calf", &self.r_calf),
            ("r_foot", &self.r_foot),
        ]
    }

    /// Borrow all 14 capsules (including the dedicated `neck` capsule).
    pub fn all_capsules(&self) -> [(&'static str, &OrientedCapsule); 14] {
        [
            ("head", &self.head),
            ("neck", &self.neck),
            ("l_upper_arm", &self.l_upper_arm),
            ("l_forearm", &self.l_forearm),
            ("l_hand", &self.l_hand),
            ("r_upper_arm", &self.r_upper_arm),
            ("r_forearm", &self.r_forearm),
            ("r_hand", &self.r_hand),
            ("l_thigh", &self.l_thigh),
            ("l_calf", &self.l_calf),
            ("l_foot", &self.l_foot),
            ("r_thigh", &self.r_thigh),
            ("r_calf", &self.r_calf),
            ("r_foot", &self.r_foot),
        ]
    }

    /// Look up a capsule volume by canonical part name (including `neck`).
    pub fn capsule_by_name(&self, name: &str) -> Option<&OrientedCapsule> {
        self.all_capsules()
            .into_iter()
            .find_map(|(n, c)| (n == name).then_some(c))
    }

    /// Look up an ellipsoid volume by canonical part name (including breasts & glutes).
    pub fn ellipsoid_by_name(&self, name: &str) -> Option<&OrientedEllipsoid> {
        self.all_ellipsoids()
            .into_iter()
            .find_map(|(n, e)| (n == name).then_some(e))
    }
}

fn sanitize_vec3(v: [f32; 3]) -> Vec3 {
    let g = Vec3::from_array(v);
    if g.is_finite() { g } else { Vec3::ZERO }
}

fn sanitize_quat(q: [f32; 4]) -> Quat {
    let g = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
    if g.is_finite() && g.length_squared() > 1e-8 {
        g.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn sanitize_radii(r: [f32; 3]) -> Vec3 {
    Vec3::new(
        if r[0].is_finite() { r[0].max(1e-3) } else { 0.05 },
        if r[1].is_finite() { r[1].max(1e-3) } else { 0.05 },
        if r[2].is_finite() { r[2].max(1e-3) } else { 0.05 },
    )
}

fn safe_radius(r: f32) -> f32 {
    if r.is_finite() { r.max(0.0) } else { 0.0 }
}

/// Finite-safe Ericson clamped segment-segment closest-point algorithm for two capsules,
/// handling parallel, zero-length/degenerate, touching, separated, and overlapping cases.
pub fn capsule_vs_capsule(a: &OrientedCapsule, b: &OrientedCapsule) -> VolumePairContact {
    let p1 = sanitize_vec3(a.start);
    let q1 = sanitize_vec3(a.end);
    let p2 = sanitize_vec3(b.start);
    let q2 = sanitize_vec3(b.end);
    let ra = safe_radius(a.radius);
    let rb = safe_radius(b.radius);

    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a_len_sq = d1.length_squared();
    let e_len_sq = d2.length_squared();
    let f = d2.dot(r);

    let eps = 1e-10f32;
    let (s, t) = if a_len_sq <= eps && e_len_sq <= eps {
        (0.0, 0.0)
    } else if a_len_sq <= eps {
        (0.0, (f / e_len_sq).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(r);
        if e_len_sq <= eps {
            ((-c / a_len_sq).clamp(0.0, 1.0), 0.0)
        } else {
            let b_dot = d1.dot(d2);
            let denom = a_len_sq * e_len_sq - b_dot * b_dot;
            let mut s_val = if denom > 1e-8 * a_len_sq * e_len_sq {
                ((b_dot * f - c * e_len_sq) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t_val = (b_dot * s_val + f) / e_len_sq;
            if t_val < 0.0 {
                t_val = 0.0;
                s_val = (-c / a_len_sq).clamp(0.0, 1.0);
            } else if t_val > 1.0 {
                t_val = 1.0;
                s_val = ((b_dot - c) / a_len_sq).clamp(0.0, 1.0);
            }
            (s_val, t_val)
        }
    };

    let c1 = p1 + d1 * s;
    let c2 = p2 + d2 * t;
    let delta = c1 - c2;
    let dist = delta.length();
    let normal = if dist > 1e-6 {
        delta / dist
    } else {
        let axis = d1.cross(Vec3::Z);
        if axis.length_squared() > 1e-6 {
            axis.normalize()
        } else {
            Vec3::NEG_Y
        }
    };

    let signed_distance_m = dist - (ra + rb);
    let penetration_mm = (-signed_distance_m).max(0.0) * 1000.0;
    let witness_a = (c1 - normal * ra).to_array();
    let witness_b = (c2 + normal * rb).to_array();

    VolumePairContact {
        signed_distance_m,
        penetration_mm,
        witness_a,
        witness_b,
        normal: normal.to_array(),
    }
}

/// Exact point-to-ellipsoid surface distance & closest surface point in the ellipsoid's
/// local axis-aligned frame: initial estimate in unit-sphere space followed by safeguarded
/// Lagrange-Newton + surface refinement.
fn point_to_ellipsoid_local(p: Vec3, a: Vec3) -> (f32, Vec3, Vec3) {
    // Symmetrize into the non-negative octant and restore signs at the end.
    let signs = Vec3::new(
        if p.x < 0.0 { -1.0 } else { 1.0 },
        if p.y < 0.0 { -1.0 } else { 1.0 },
        if p.z < 0.0 { -1.0 } else { 1.0 },
    );
    let pa = p.abs();
    let ax = a.x;
    let ay = a.y;
    let az = a.z;

    let min_a = ax.min(ay).min(az);
    if pa.length_squared() <= 1e-12 {
        let (q_local, n_local) = if (ay - min_a).abs() <= 1e-6 {
            (Vec3::new(0.0, -ay, 0.0), Vec3::new(0.0, -1.0, 0.0))
        } else if (ax - min_a).abs() <= 1e-6 {
            (Vec3::new(ax, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0))
        } else {
            (Vec3::new(0.0, 0.0, az), Vec3::new(0.0, 0.0, 1.0))
        };
        return (-min_a, q_local, n_local);
    }

    let g = (pa.x / ax).powi(2) + (pa.y / ay).powi(2) + (pa.z / az).powi(2);

    let q_pos = if g > 1.0 {
        // Point is strictly outside the ellipsoid: solve F(lam) = 0 on (0, lam_hi].
        let ap = Vec3::new(ax * pa.x, ay * pa.y, az * pa.z);
        let mut lo = 0.0f32;
        let mut hi = (3.0f32.sqrt() * ap.length()) + 1.0;

        // Initial estimate from unit-sphere radial projection distance.
        let unit_norm = Vec3::new(pa.x / ax, pa.y / ay, pa.z / az).length();
        let q_init = Vec3::new(pa.x / unit_norm, pa.y / unit_norm, pa.z / unit_norm);
        let mut lam = ((pa - q_init).length() * min_a).clamp(lo + 1e-9, hi * 0.95);

        let a2 = [ax * ax, ay * ay, az * az];
        let ap2 = [ap.x * ap.x, ap.y * ap.y, ap.z * ap.z];
        for _ in 0..16 {
            let mut f_val = -1.0f32;
            let mut df_val = 0.0f32;
            for i in 0..3 {
                let d = a2[i] + lam;
                f_val += ap2[i] / (d * d);
                df_val -= 2.0 * ap2[i] / (d * d * d);
            }
            if f_val.abs() <= 1e-6 {
                break;
            }
            if f_val > 0.0 {
                lo = lam;
            } else {
                hi = lam;
            }
            let cand = if df_val.abs() > 1e-12 {
                lam - f_val / df_val
            } else {
                0.5 * (lo + hi)
            };
            lam = if cand > lo && cand < hi {
                cand
            } else {
                0.5 * (lo + hi)
            };
        }
        Vec3::new(
            (a2[0] * pa.x) / (a2[0] + lam),
            (a2[1] * pa.y) / (a2[1] + lam),
            (a2[2] * pa.z) / (a2[2] + lam),
        )
    } else {
        // Point is on or inside the ellipsoid: check active axes and solve in well-conditioned mu > 0.
        let a_arr = [ax, ay, az];
        let p_arr = [pa.x, pa.y, pa.z];
        let a2 = [ax * ax, ay * ay, az * az];

        // Find smallest semi-axis among non-zero coordinate axes (or overall min when on axis plane).
        let min_active_a2 = (0..3)
            .filter(|&i| p_arr[i] > 1e-7)
            .map(|i| a2[i])
            .fold(f32::INFINITY, f32::min);

        let min_all_a2 = min_a * min_a;
        let on_min_plane = (0..3)
            .filter(|&i| a2[i] <= min_all_a2 + 1e-6)
            .all(|i| p_arr[i] <= 1e-7);

        let mut resolved = None;
        if on_min_plane {
            let mut sum_other = 0.0f32;
            let mut q_plane = [0.0f32; 3];
            for i in 0..3 {
                if a2[i] > min_all_a2 + 1e-6 {
                    let denom = (a2[i] - min_all_a2).max(1e-8);
                    let ratio = (a_arr[i] * p_arr[i]) / denom;
                    sum_other += ratio * ratio;
                    q_plane[i] = (a2[i] * p_arr[i]) / denom;
                }
            }
            if sum_other < 1.0 {
                // Prefer Y (-Y front) if Y is among the smallest axes, else first min axis.
                let min_idx = if (a2[1] - min_all_a2).abs() <= 1e-6 {
                    1
                } else {
                    (0..3)
                        .find(|&i| (a2[i] - min_all_a2).abs() <= 1e-6)
                        .unwrap_or(0)
                };
                let rem = (1.0 - sum_other).max(0.0).sqrt();
                q_plane[min_idx] = a_arr[min_idx] * rem;
                let mut q_signed = Vec3::from_array(q_plane) * signs;
                if min_idx == 1 && pa.y <= 1e-7 {
                    q_signed.y = -q_plane[1];
                }
                resolved = Some(q_signed);
            }
        }

        if let Some(q_exact) = resolved {
            let n_out = Vec3::new(q_exact.x / a2[0], q_exact.y / a2[1], q_exact.z / a2[2])
                .normalize_or(Vec3::NEG_Y);
            let dist = -(p - q_exact).length();
            return (dist, q_exact, n_out);
        }

        let delta = [
            (a2[0] - min_active_a2).max(0.0),
            (a2[1] - min_active_a2).max(0.0),
            (a2[2] - min_active_a2).max(0.0),
        ];
        let ap2 = [
            (a_arr[0] * p_arr[0]).powi(2),
            (a_arr[1] * p_arr[1]).powi(2),
            (a_arr[2] * p_arr[2]).powi(2),
        ];
        let s0_sq: f32 = (0..3)
            .filter(|&i| delta[i] <= 1e-8 && p_arr[i] > 1e-7)
            .map(|i| ap2[i])
            .sum();
        let mut lo = s0_sq.sqrt();
        let mut hi = min_active_a2;
        let mut mu = 0.5 * (lo + hi);

        for _ in 0..16 {
            let mut f_val = -1.0f32;
            let mut df_val = 0.0f32;
            for i in 0..3 {
                if p_arr[i] > 1e-7 {
                    let d = (delta[i] + mu).max(1e-9);
                    f_val += ap2[i] / (d * d);
                    df_val -= 2.0 * ap2[i] / (d * d * d);
                }
            }
            if f_val.abs() <= 1e-6 {
                break;
            }
            if f_val > 0.0 {
                lo = mu;
            } else {
                hi = mu;
            }
            let cand = if df_val.abs() > 1e-12 {
                mu - f_val / df_val
            } else {
                0.5 * (lo + hi)
            };
            mu = if cand > lo && cand < hi {
                cand
            } else {
                0.5 * (lo + hi)
            };
        }

        Vec3::new(
            if p_arr[0] > 1e-7 {
                (a2[0] * p_arr[0]) / (delta[0] + mu).max(1e-9)
            } else {
                0.0
            },
            if p_arr[1] > 1e-7 {
                (a2[1] * p_arr[1]) / (delta[1] + mu).max(1e-9)
            } else {
                0.0
            },
            if p_arr[2] > 1e-7 {
                (a2[2] * p_arr[2]) / (delta[2] + mu).max(1e-9)
            } else {
                0.0
            },
        )
    };

    // Re-project onto ellipsoid surface with 3 tangent-Newton refinement steps to eliminate
    // any residual floating-point drift on highly eccentric Heavy/Muscular builds.
    let mut q_signed = q_pos * signs;
    let inv_a = Vec3::new(1.0 / ax, 1.0 / ay, 1.0 / az);
    let inv_a2 = inv_a * inv_a;
    for _ in 0..3 {
        let u = q_signed * inv_a;
        let u_len = u.length();
        if u_len > 1e-6 {
            q_signed = (u / u_len) * a;
        }
        let n_grad = (q_signed * inv_a2).normalize_or(Vec3::NEG_Y);
        let diff = p - q_signed;
        let tangent = diff - n_grad * diff.dot(n_grad);
        let step = q_signed + tangent * 0.25;
        let step_u = step * inv_a;
        let step_len = step_u.length();
        if step_len > 1e-6 && (p - (step_u / step_len) * a).length_squared() < diff.length_squared()
        {
            q_signed = (step_u / step_len) * a;
        }
    }

    let n_out = (q_signed * inv_a2).normalize_or(Vec3::NEG_Y);
    let raw_dist = (p - q_signed).length();
    let signed_dist = if g > 1.0 { raw_dist } else { -raw_dist };
    (signed_dist, q_signed, n_out)
}

/// Finite-safe capsule-vs-ellipsoid distance & penetration solver.
///
/// Transforms the capsule segment into the ellipsoid's local frame, computes a unit-sphere
/// initial closest parameter alongside multi-sample golden-section refinement, refines onto
/// the anisotropic ellipsoid surface, and maps Euclidean penetration depth and witness points
/// back to world space.
pub fn capsule_vs_ellipsoid(a: &OrientedCapsule, b: &OrientedEllipsoid) -> VolumePairContact {
    let cap_p0 = sanitize_vec3(a.start);
    let cap_p1 = sanitize_vec3(a.end);
    let cap_r = safe_radius(a.radius);

    let ell_c = sanitize_vec3(b.center);
    let ell_rot = sanitize_quat(b.rotation);
    let ell_inv_rot = ell_rot.inverse();
    let radii = sanitize_radii(b.radii);

    let p0 = ell_inv_rot * (cap_p0 - ell_c);
    let p1 = ell_inv_rot * (cap_p1 - ell_c);
    let dp = p1 - p0;

    let eval_s = |s: f32| -> (f32, Vec3, Vec3, Vec3) {
        let pt = p0 + dp * s.clamp(0.0, 1.0);
        let (d, q, n) = point_to_ellipsoid_local(pt, radii);
        (d, pt, q, n)
    };

    if dp.length_squared() <= 1e-10 {
        let (d_center, pt, q_local, n_local) = eval_s(0.0);
        let signed_distance_m = d_center - cap_r;
        let penetration_mm = (-signed_distance_m).max(0.0) * 1000.0;
        let n_world = (ell_rot * n_local).normalize_or(Vec3::NEG_Y);
        let c_world = ell_c + ell_rot * pt;
        let witness_b = ell_c + ell_rot * q_local;
        let witness_a = c_world - n_world * cap_r;
        return VolumePairContact {
            signed_distance_m,
            penetration_mm,
            witness_a: witness_a.to_array(),
            witness_b: witness_b.to_array(),
            normal: n_world.to_array(),
        };
    }

    // Unit-sphere initial estimate + uniform bracket sweep so grazing angles never hit local minima.
    let u0 = p0 / radii;
    let du = (p1 / radii) - u0;
    let du_sq = du.length_squared();
    let s_unit = if du_sq > 1e-10 {
        (-u0.dot(du) / du_sq).clamp(0.0, 1.0)
    } else {
        0.5
    };

    let mut best_s = s_unit;
    let mut best_eval = eval_s(best_s);
    const SAMPLES: usize = 9;
    let mut best_idx = 0usize;
    let mut sample_d = [0.0f32; SAMPLES];
    for (idx, item) in sample_d.iter_mut().enumerate() {
        let s = idx as f32 / (SAMPLES - 1) as f32;
        let ev = eval_s(s);
        *item = ev.0;
        if ev.0 < best_eval.0 {
            best_eval = ev;
            best_s = s;
            best_idx = idx;
        }
    }

    let step = 1.0 / (SAMPLES - 1) as f32;
    let mut lo = if (best_s - s_unit).abs() < 1e-5 {
        (s_unit - step).max(0.0)
    } else if best_idx > 0 {
        (best_idx - 1) as f32 * step
    } else {
        0.0
    };
    let mut hi = if (best_s - s_unit).abs() < 1e-5 {
        (s_unit + step).min(1.0)
    } else if best_idx + 1 < SAMPLES {
        (best_idx + 1) as f32 * step
    } else {
        1.0
    };

    // Golden-section minimization on [lo, hi].
    const PHI_INV: f32 = 0.618_034;
    let mut c = hi - PHI_INV * (hi - lo);
    let mut d = lo + PHI_INV * (hi - lo);
    let mut fc = eval_s(c);
    let mut fd = eval_s(d);
    if fc.0 < best_eval.0 {
        best_eval = fc;
    }
    if fd.0 < best_eval.0 {
        best_eval = fd;
    }
    for _ in 0..10 {
        if fc.0 < fd.0 {
            hi = d;
            d = c;
            fd = fc;
            c = hi - PHI_INV * (hi - lo);
            fc = eval_s(c);
            if fc.0 < best_eval.0 {
                best_eval = fc;
            }
        } else {
            lo = c;
            c = d;
            fc = fd;
            d = lo + PHI_INV * (hi - lo);
            fd = eval_s(d);
            if fd.0 < best_eval.0 {
                best_eval = fd;
            }
        }
    }

    let (d_center, pt_local, q_local, n_local) = best_eval;
    let signed_distance_m = d_center - cap_r;
    let penetration_mm = (-signed_distance_m).max(0.0) * 1000.0;
    let n_world = (ell_rot * n_local).normalize_or(Vec3::NEG_Y);
    let c_world = ell_c + ell_rot * pt_local;
    let witness_b = ell_c + ell_rot * q_local;
    let witness_a = c_world - n_world * cap_r;

    VolumePairContact {
        signed_distance_m,
        penetration_mm,
        witness_a: witness_a.to_array(),
        witness_b: witness_b.to_array(),
        normal: n_world.to_array(),
    }
}

/// Finite-safe oriented ellipsoid-vs-ellipsoid distance & penetration depth solver
/// using Minkowski support-function maximization over the unit sphere (MTD when overlapping,
/// exact Euclidean distance when separated).
pub fn ellipsoid_vs_ellipsoid(a: &OrientedEllipsoid, b: &OrientedEllipsoid) -> VolumePairContact {
    let ca = sanitize_vec3(a.center);
    let ra = sanitize_quat(a.rotation);
    let aa = sanitize_radii(a.radii);

    let cb = sanitize_vec3(b.center);
    let rb = sanitize_quat(b.rotation);
    let ab = sanitize_radii(b.radii);

    let ra_inv = ra.inverse();
    let rb_inv = rb.inverse();
    let diff_c = ca - cb;

    let eval_dir = |u: Vec3| -> (f32, Vec3, Vec3) {
        let u = u.normalize_or(Vec3::NEG_Y);
        let la = ra_inv * u;
        let lb = rb_inv * u;
        let sa_vec = aa * la;
        let sb_vec = ab * lb;
        let ha = sa_vec.length().max(1e-6);
        let hb = sb_vec.length().max(1e-6);

        // Support of A in -u and support of B in +u.
        let sup_a = ca - ra * ((aa * aa * la) / ha);
        let sup_b = cb + rb * ((ab * ab * lb) / hb);
        let gap = diff_c.dot(u) - (ha + hb);
        (gap, sup_a, sup_b)
    };

    // Seed unit directions: center delta, local axes of A & B, and octahedral diagonals.
    let mut seeds = Vec::with_capacity(28);
    if diff_c.length_squared() > 1e-8 {
        seeds.push(diff_c.normalize());
    }
    for axis in [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ] {
        seeds.push(ra * axis);
        seeds.push(rb * axis);
    }
    for sx in [-1.0f32, 1.0] {
        for sy in [-1.0f32, 1.0] {
            for sz in [-1.0f32, 1.0] {
                seeds.push(Vec3::new(sx, sy, sz).normalize());
            }
        }
    }

    let mut best_u = seeds[0].normalize_or(Vec3::NEG_Y);
    let mut best_res = eval_dir(best_u);
    for seed in seeds.into_iter().skip(1) {
        let u = seed.normalize_or(Vec3::NEG_Y);
        let res = eval_dir(u);
        if res.0 > best_res.0 {
            best_u = u;
            best_res = res;
        }
    }

    // Projected gradient ascent on S^2 for exact separating / MTD axis.
    for _ in 0..14 {
        let (_gap, sup_a, sup_b) = best_res;
        let grad = sup_a - sup_b;
        let tangent = grad - best_u * grad.dot(best_u);
        let t_len = tangent.length();
        if t_len < 1e-5 {
            break;
        }
        let dir = tangent / t_len;
        let mut step = 0.35f32;
        let mut improved = false;
        for _ in 0..5 {
            let cand_u = (best_u + dir * step).normalize_or(best_u);
            let cand_res = eval_dir(cand_u);
            if cand_res.0 > best_res.0 + 1e-6 {
                best_u = cand_u;
                best_res = cand_res;
                improved = true;
                break;
            }
            step *= 0.4;
        }
        if !improved {
            break;
        }
    }

    let (signed_distance_m, witness_a, witness_b) = best_res;
    let penetration_mm = (-signed_distance_m).max(0.0) * 1000.0;
    VolumePairContact {
        signed_distance_m,
        penetration_mm,
        witness_a: witness_a.to_array(),
        witness_b: witness_b.to_array(),
        normal: best_u.to_array(),
    }
}

/// Lowest vertical point of an [`OrientedEllipsoid`] in world Z.
fn ellipsoid_min_z(e: &OrientedEllipsoid) -> f32 {
    let center = sanitize_vec3(e.center);
    let rot = sanitize_quat(e.rotation);
    let radii = sanitize_radii(e.radii);
    let local_z = rot.inverse() * Vec3::Z;
    let support_z = (radii * local_z).length();
    center.z - support_z
}

/// Lowest vertical point of an [`OrientedCapsule`] in world Z.
fn capsule_min_z(c: &OrientedCapsule) -> f32 {
    let p0 = sanitize_vec3(c.start);
    let p1 = sanitize_vec3(c.end);
    let r = safe_radius(c.radius);
    p0.z.min(p1.z) - r
}

/// Refine a broadphase contact using a high-resolution parent-bone [`LocalSdfGrid`].
///
/// Evaluates `sdf_grid.sample_world(bone_world, query_world)` and returns a refined
/// [`VolumePairContact`] when `signed_distance_m <= 0.05`. Falls back to `broadphase_contact`
/// if `query_world` is outside the local SDF grid bounds.
pub fn refine_contact_with_local_sdf(
    broadphase_contact: Option<&VolumePairContact>,
    sdf_grid: &LocalSdfGrid,
    bone_world: TransformPod,
    query_world: Vec3,
) -> Option<VolumePairContact> {
    if !query_world.is_finite() {
        return broadphase_contact.copied();
    }
    let Some((signed_distance_m, normal_world)) = sdf_grid.sample_world(bone_world, query_world)
    else {
        return broadphase_contact.copied();
    };
    if !signed_distance_m.is_finite() || signed_distance_m > 0.05 {
        return None;
    }
    let normal = normal_world.try_normalize().unwrap_or(Vec3::Z);
    let penetration_mm = (-signed_distance_m * 1000.0).max(0.0);
    let witness_a = query_world.to_array();
    let witness_b = (query_world - normal * signed_distance_m).to_array();
    Some(VolumePairContact {
        signed_distance_m,
        penetration_mm,
        witness_a,
        witness_b,
        normal: normal.to_array(),
    })
}

/// Split excess penetration push-out across actors A and B proportional to their `compliance`.
///
/// Returns `(push_a_world, push_b_world)` in meters. When `contact.penetration_mm <= max_squish_mm`,
/// returns `(Vec3::ZERO, Vec3::ZERO)`. Negative or non-finite compliances are clamped to `0.0`;
/// if both are `0.0`, the push-out is split 50/50.
pub fn compute_bidirectional_yield_pushout(
    contact: &VolumePairContact,
    compliance_a: f32,
    compliance_b: f32,
    max_squish_mm: f32,
) -> (Vec3, Vec3) {
    let max_squish = if max_squish_mm.is_finite() {
        max_squish_mm.max(0.0)
    } else {
        0.0
    };
    let pen = if contact.penetration_mm.is_finite() {
        contact.penetration_mm
    } else {
        0.0
    };
    let excess_mm = (pen - max_squish).max(0.0);
    if excess_mm <= 0.0 {
        return (Vec3::ZERO, Vec3::ZERO);
    }
    let excess_m = excess_mm * 0.001;
    let normal = Vec3::from_array(contact.normal)
        .try_normalize()
        .unwrap_or(Vec3::Z);

    let ca = if compliance_a.is_finite() {
        compliance_a.max(0.0)
    } else {
        0.0
    };
    let cb = if compliance_b.is_finite() {
        compliance_b.max(0.0)
    } else {
        0.0
    };
    let sum = ca + cb;
    let (wa, wb) = if !sum.is_finite() || sum <= 1e-8 {
        (0.5, 0.5)
    } else {
        (ca / sum, cb / sum)
    };

    (normal * (excess_m * wa), -normal * (excess_m * wb))
}

/// Measure maximum penetration (mm) of any foot or body volume below `ground_z` (`>= 0.0`).
pub fn ground_penetration_mm(vol: &ActorBodyVolume, ground_z: f32) -> f32 {
    let gz = if ground_z.is_finite() { ground_z } else { 0.0 };
    let mut min_z = f32::INFINITY;
    for (_, e) in vol.ellipsoids() {
        min_z = min_z.min(ellipsoid_min_z(e));
    }
    for (_, c) in vol.capsules() {
        min_z = min_z.min(capsule_min_z(c));
    }
    if min_z.is_finite() {
        (gz - min_z).max(0.0) * 1000.0
    } else {
        0.0
    }
}

fn part_matches(pattern: &str, actual: &str) -> bool {
    pattern == "*" || actual == "*" || pattern == actual
}

fn rule_subsumes(overriding: &ContactRuleSpec, earlier: &ContactRuleSpec) -> bool {
    let direct = (overriding.part_a == "*" || overriding.part_a == earlier.part_a)
        && (overriding.part_b == "*" || overriding.part_b == earlier.part_b);
    let swapped = (overriding.part_a == "*" || overriding.part_a == earlier.part_b)
        && (overriding.part_b == "*" || overriding.part_b == earlier.part_a);
    direct || swapped
}

/// Returns `true` if `rule` applies to the unordered body-proxy pair `(part_a, part_b)`.
pub fn contact_rule_matches_pair(rule: &ContactRuleSpec, part_a: &str, part_b: &str) -> bool {
    (part_matches(&rule.part_a, part_a) && part_matches(&rule.part_b, part_b))
        || (part_matches(&rule.part_a, part_b) && part_matches(&rule.part_b, part_a))
}

/// Find the highest-precedence effective [`ContactRuleSpec`] matching `(part_a, part_b)`.
pub fn effective_contact_rule_for_pair<'a>(
    rules: &'a [ContactRuleSpec],
    part_a: &str,
    part_b: &str,
) -> Option<&'a ContactRuleSpec> {
    rules
        .iter()
        .rev()
        .find(|r| contact_rule_matches_pair(r, part_a, part_b))
}

/// Resolve the effective contact rules for `node` by merging its optional `contact_profile`
/// (preferring `<pack_id>:<name>` when unqualified) followed by node-local `node.contact_rules`
/// overriding matching/subsumed pairs.
pub fn resolve_node_contact_rules(
    node: &NodeSpec,
    profiles: &BTreeMap<String, ContactProfileSpec>,
    pack_id: Option<&str>,
) -> Vec<ContactRuleSpec> {
    let profile = node.contact_profile.as_deref().and_then(|name| {
        if let Some(pid) = pack_id.filter(|s| !s.is_empty()) {
            if !name.contains(':') {
                let scoped = format!("{pid}:{name}");
                if let Some(p) = profiles.get(&scoped) {
                    return Some(p);
                }
            } else if let Some(bare) = name.strip_prefix(&format!("{pid}:")) {
                if let Some(p) = profiles.get(name).or_else(|| profiles.get(bare)) {
                    return Some(p);
                }
            }
        }
        profiles.get(name)
    });

    let mut merged: Vec<ContactRuleSpec> = profile.map(|p| p.rules.clone()).unwrap_or_default();
    for local_rule in &node.contact_rules {
        merged.retain(|existing| !rule_subsumes(local_rule, existing));
        merged.push(local_rule.clone());
    }
    merged
}

fn expand_contact_part<'a>(part: &'a str, scratch: &'a mut [String; 1]) -> Vec<&'a str> {
    if part == "*" {
        CANONICAL_BODY_PROXY_PARTS.to_vec()
    } else {
        scratch[0] = part.to_string();
        vec![scratch[0].as_str()]
    }
}

fn upsert_expected_contact(expected: &mut Vec<ExpectedContact>, entry: ExpectedContact) {
    if let Some(existing) = expected.iter_mut().find(|ec| {
        (ec.role_a == entry.role_a
            && ec.part_a == entry.part_a
            && ec.role_b == entry.role_b
            && ec.part_b == entry.part_b)
            || (ec.role_a == entry.role_b
                && ec.part_a == entry.part_b
                && ec.role_b == entry.role_a
                && ec.part_b == entry.part_a)
    }) {
        existing.max_squish_mm = entry.max_squish_mm;
        existing.allow_overlap = entry.allow_overlap;
        existing.reason = entry.reason;
    } else {
        expected.push(entry);
    }
}

/// Apply declarative `rules` for actor pair `(role_a, role_b)` onto an existing [`ExpectedContact`] list.
///
/// - `AllowOverlap`: adds/updates matching pair(s) with `allow_overlap = true`.
/// - `SurfaceContact`: adds/updates matching pair(s) with `max_squish_mm = rule.max_depth_mm.unwrap_or(25.0)`
///   and `allow_overlap = false`.
/// - `Forbid`: removes any default/inherited expected allowance for that pair.
/// - Supports `"*"` wildcards cleanly on `part_a` and/or `part_b`.
pub fn apply_contact_rules_to_expected(
    rules: &[ContactRuleSpec],
    role_a: &str,
    role_b: &str,
    expected: &mut Vec<ExpectedContact>,
) {
    for rule in rules {
        match rule.mode {
            ContactRuleMode::Forbid => {
                expected.retain(|ec| {
                    let same_roles = (ec.role_a == role_a && ec.role_b == role_b)
                        || (ec.role_a == role_b && ec.role_b == role_a);
                    !(same_roles && contact_rule_matches_pair(rule, &ec.part_a, &ec.part_b))
                });
            }
            ContactRuleMode::AllowOverlap | ContactRuleMode::SurfaceContact => {
                let allow_overlap = rule.mode == ContactRuleMode::AllowOverlap;
                let max_squish_mm = if allow_overlap {
                    f32::INFINITY
                } else {
                    rule.max_depth_mm.filter(|d| d.is_finite()).unwrap_or(25.0).max(0.0)
                };
                let reason = if allow_overlap {
                    "contact_rule_allow_overlap"
                } else {
                    "contact_rule_surface"
                };
                let mut scratch_a = [String::new()];
                let mut scratch_b = [String::new()];
                let parts_a = expand_contact_part(&rule.part_a, &mut scratch_a);
                let parts_b = expand_contact_part(&rule.part_b, &mut scratch_b);
                for &pa in &parts_a {
                    for &pb in &parts_b {
                        upsert_expected_contact(
                            expected,
                            ExpectedContact {
                                role_a: role_a.to_string(),
                                part_a: pa.to_string(),
                                role_b: role_b.to_string(),
                                part_b: pb.to_string(),
                                max_squish_mm,
                                allow_overlap,
                                reason: reason.to_string(),
                            },
                        );
                        if pa != pb {
                            upsert_expected_contact(
                                expected,
                                ExpectedContact {
                                    role_a: role_a.to_string(),
                                    part_a: pb.to_string(),
                                    role_b: role_b.to_string(),
                                    part_b: pa.to_string(),
                                    max_squish_mm,
                                    allow_overlap,
                                    reason: reason.to_string(),
                                },
                            );
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn find_expected_contact<'a>(
    expected_contacts: &'a [ExpectedContact],
    role_a: &str,
    part_a: &str,
    role_b: &str,
    part_b: &str,
) -> Option<&'a ExpectedContact> {
    expected_contacts.iter().rfind(|ec| {
        (ec.role_a == role_a
            && part_matches(&ec.part_a, part_a)
            && ec.role_b == role_b
            && part_matches(&ec.part_b, part_b))
            || (ec.role_a == role_b
                && part_matches(&ec.part_a, part_b)
                && ec.role_b == role_a
                && part_matches(&ec.part_b, part_a))
    })
}

fn record_sample(
    out: &mut Vec<PenetrationSample>,
    expected_contacts: &[ExpectedContact],
    role_a: &str,
    part_a: &str,
    role_b: &str,
    part_b: &str,
    contact: VolumePairContact,
) {
    if !contact.penetration_mm.is_finite() || contact.penetration_mm <= 1e-3 {
        return;
    }
    let matched = find_expected_contact(expected_contacts, role_a, part_a, role_b, part_b);
    let wa = Vec3::from_array(contact.witness_a);
    let wb = Vec3::from_array(contact.witness_b);
    let midpoint = ((wa + wb) * 0.5).to_array();
    out.push(PenetrationSample {
        role_a: role_a.to_string(),
        part_a: part_a.to_string(),
        role_b: role_b.to_string(),
        part_b: part_b.to_string(),
        depth_mm: contact.penetration_mm,
        witness_a: contact.witness_a,
        witness_b: contact.witness_b,
        midpoint,
        normal: contact.normal,
        expected: matched.is_some(),
        allowed_squish_mm: matched.map_or(0.0, |m| {
            if m.allow_overlap {
                f32::INFINITY
            } else {
                m.max_squish_mm
            }
        }),
    });
}

fn spheres_disjoint(ca: Vec3, ra: f32, cb: Vec3, rb: f32) -> bool {
    let limit = ra + rb + 1e-4;
    (ca - cb).length_squared() > limit * limit
}

fn capsule_bound(c: &OrientedCapsule) -> (Vec3, f32) {
    let p0 = sanitize_vec3(c.start);
    let p1 = sanitize_vec3(c.end);
    let mid = (p0 + p1) * 0.5;
    let half = (p1 - p0).length() * 0.5 + safe_radius(c.radius);
    (mid, half)
}

fn ellipsoid_bound(e: &OrientedEllipsoid) -> (Vec3, f32) {
    let c = sanitize_vec3(e.center);
    let r = sanitize_radii(e.radii);
    (c, r.x.max(r.y).max(r.z))
}

/// Evaluate all pairwise volume intersections between `vol_a` and `vol_b`, tagging any
/// matches in `expected_contacts` as `expected = true` while sorting deepest overlaps first.
pub fn check_actor_pair_penetrations(
    vol_a: &ActorBodyVolume,
    vol_b: &ActorBodyVolume,
    expected_contacts: &[ExpectedContact],
) -> Vec<PenetrationSample> {
    let mut out = Vec::new();
    let e_a = vol_a.ellipsoids();
    let e_b = vol_b.ellipsoids();
    let c_a = vol_a.capsules();
    let c_b = vol_b.capsules();

    let ea_bounds: [(Vec3, f32); 3] = e_a.map(|(_, e)| ellipsoid_bound(e));
    let eb_bounds: [(Vec3, f32); 3] = e_b.map(|(_, e)| ellipsoid_bound(e));
    let ca_bounds: [(Vec3, f32); 13] = c_a.map(|(_, c)| capsule_bound(c));
    let cb_bounds: [(Vec3, f32); 13] = c_b.map(|(_, c)| capsule_bound(c));

    // 1. Torso ellipsoids vs torso ellipsoids (3 x 3).
    for (ia, (na, ea)) in e_a.iter().enumerate() {
        for (ib, (nb, eb)) in e_b.iter().enumerate() {
            if spheres_disjoint(ea_bounds[ia].0, ea_bounds[ia].1, eb_bounds[ib].0, eb_bounds[ib].1) {
                continue;
            }
            let contact = ellipsoid_vs_ellipsoid(ea, eb);
            record_sample(
                &mut out,
                expected_contacts,
                &vol_a.role,
                na,
                &vol_b.role,
                nb,
                contact,
            );
        }
    }

    // 2. Capsules of A vs ellipsoids of B (13 x 3).
    for (ia, (na, ca)) in c_a.iter().enumerate() {
        for (ib, (nb, eb)) in e_b.iter().enumerate() {
            if spheres_disjoint(ca_bounds[ia].0, ca_bounds[ia].1, eb_bounds[ib].0, eb_bounds[ib].1) {
                continue;
            }
            let contact = capsule_vs_ellipsoid(ca, eb);
            record_sample(
                &mut out,
                expected_contacts,
                &vol_a.role,
                na,
                &vol_b.role,
                nb,
                contact,
            );
        }
    }

    // 3. Ellipsoids of A vs capsules of B (3 x 13), flipping witnesses/normal into A->B convention.
    for (ia, (na, ea)) in e_a.iter().enumerate() {
        for (ib, (nb, cb)) in c_b.iter().enumerate() {
            if spheres_disjoint(ea_bounds[ia].0, ea_bounds[ia].1, cb_bounds[ib].0, cb_bounds[ib].1) {
                continue;
            }
            let mut contact = capsule_vs_ellipsoid(cb, ea);
            std::mem::swap(&mut contact.witness_a, &mut contact.witness_b);
            contact.normal = [
                -contact.normal[0],
                -contact.normal[1],
                -contact.normal[2],
            ];
            record_sample(
                &mut out,
                expected_contacts,
                &vol_a.role,
                na,
                &vol_b.role,
                nb,
                contact,
            );
        }
    }

    // 4. Capsules of A vs capsules of B (13 x 13).
    for (ia, (na, ca)) in c_a.iter().enumerate() {
        for (ib, (nb, cb)) in c_b.iter().enumerate() {
            if spheres_disjoint(ca_bounds[ia].0, ca_bounds[ia].1, cb_bounds[ib].0, cb_bounds[ib].1) {
                continue;
            }
            let contact = capsule_vs_capsule(ca, cb);
            record_sample(
                &mut out,
                expected_contacts,
                &vol_a.role,
                na,
                &vol_b.role,
                nb,
                contact,
            );
        }
    }

    out.sort_by(|x, y| {
        y.depth_mm
            .total_cmp(&x.depth_mm)
            .then_with(|| x.part_a.cmp(&y.part_a))
            .then_with(|| x.part_b.cmp(&y.part_b))
    });
    out
}

/// Evaluate non-adjacent anatomical self-collisions on a single [`ActorBodyVolume`]
/// (forearms/hands against torso/head/pelvis/thighs/breasts/glutes, and cross-limb overlaps).
pub fn check_actor_self_collisions(vol: &ActorBodyVolume) -> Vec<PenetrationSample> {
    let mut out = Vec::new();
    let check_cap_vs_ell = |out: &mut Vec<PenetrationSample>,
                            cap_name: &'static str,
                            cap: &OrientedCapsule,
                            ell_name: &'static str,
                            ell: &OrientedEllipsoid| {
        let contact = capsule_vs_ellipsoid(cap, ell);
        if contact.penetration_mm > 1.0 {
            record_sample(out, &[], &vol.role, cap_name, &vol.role, ell_name, contact);
        }
    };
    let check_cap_vs_cap = |out: &mut Vec<PenetrationSample>,
                            a_name: &'static str,
                            a: &OrientedCapsule,
                            b_name: &'static str,
                            b: &OrientedCapsule| {
        let contact = capsule_vs_capsule(a, b);
        if contact.penetration_mm > 1.0 {
            record_sample(out, &[], &vol.role, a_name, &vol.role, b_name, contact);
        }
    };

    // Forearms & hands against non-adjacent torso/breast/glute/pelvis ellipsoids and head/thighs.
    for (name, cap) in [
        ("l_forearm", &vol.l_forearm),
        ("l_hand", &vol.l_hand),
        ("r_forearm", &vol.r_forearm),
        ("r_hand", &vol.r_hand),
    ] {
        for (e_name, ell) in vol.all_ellipsoids() {
            check_cap_vs_ell(&mut out, name, cap, e_name, ell);
        }
        check_cap_vs_cap(&mut out, name, cap, "head", &vol.head);
        check_cap_vs_cap(&mut out, name, cap, "l_thigh", &vol.l_thigh);
        check_cap_vs_cap(&mut out, name, cap, "r_thigh", &vol.r_thigh);
    }
    // Cross-arm forearm overlap and thigh-vs-opposite-calf overlap.
    check_cap_vs_cap(&mut out, "l_forearm", &vol.l_forearm, "r_forearm", &vol.r_forearm);
    check_cap_vs_cap(&mut out, "l_thigh", &vol.l_thigh, "r_calf", &vol.r_calf);
    check_cap_vs_cap(&mut out, "r_thigh", &vol.r_thigh, "l_calf", &vol.l_calf);

    out.sort_by(|x, y| {
        y.depth_mm
            .total_cmp(&x.depth_mm)
            .then_with(|| x.part_a.cmp(&y.part_a))
            .then_with(|| x.part_b.cmp(&y.part_b))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{manifest::PostureState, pose_eval::evaluate_actor_rig_pose};
    use backlot_bridge::LimbSlot;

    #[test]
    fn capsule_vs_capsule_exact_distances_parallel_and_degenerate() {
        let a = OrientedCapsule {
            start: [0.0, 0.0, 0.0],
            end: [0.0, 0.0, 1.0],
            radius: 0.05,
        };
        // Separated by 50 mm (center dist 0.15, sum radii 0.10).
        let b_sep = OrientedCapsule {
            start: [0.15, 0.0, 0.0],
            end: [0.15, 0.0, 1.0],
            radius: 0.05,
        };
        let sep = capsule_vs_capsule(&a, &b_sep);
        assert!((sep.signed_distance_m - 0.05).abs() < 1e-5);
        assert_eq!(sep.penetration_mm, 0.0);

        // Touching at x = 0.10.
        let b_touch = OrientedCapsule {
            start: [0.10, 0.0, 0.2],
            end: [0.10, 0.0, 0.8],
            radius: 0.05,
        };
        let touch = capsule_vs_capsule(&a, &b_touch);
        assert!(touch.signed_distance_m.abs() < 1e-5);
        assert!(touch.penetration_mm < 1e-3);

        // Overlapping by 30 mm (center dist 0.07, sum radii 0.10).
        let b_ov = OrientedCapsule {
            start: [0.07, 0.0, 0.0],
            end: [0.07, 0.0, 1.0],
            radius: 0.05,
        };
        let ov = capsule_vs_capsule(&a, &b_ov);
        assert!((ov.penetration_mm - 30.0).abs() < 1e-3);

        // Degenerate zero-length capsules stay finite and accurate.
        let deg_a = OrientedCapsule {
            start: [0.0, 0.0, 0.0],
            end: [0.0, 0.0, 0.0],
            radius: 0.04,
        };
        let deg_b = OrientedCapsule {
            start: [0.0, 0.05, 0.0],
            end: [0.0, 0.05, 0.0],
            radius: 0.04,
        };
        let deg = capsule_vs_capsule(&deg_a, &deg_b);
        assert!(deg.penetration_mm.is_finite());
        assert!((deg.penetration_mm - 30.0).abs() < 1e-3);
    }

    #[test]
    fn capsule_vs_ellipsoid_and_ellipsoid_vs_ellipsoid_anisotropic_heavy_belly() {
        // Anisotropic Heavy belly rotated 90 deg around Z: rx=0.23, ry=0.18 -> after 90 deg Z, X has 0.18 and Y has 0.23.
        let ell = OrientedEllipsoid {
            center: [0.0, 0.0, 1.0],
            rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array(),
            radii: [0.23, 0.18, 0.15],
        };

        // Separated by 40 mm along +Y (semi-axis along world Y is rx = 0.23; cap r = 0.05 -> center at 0.32).
        let cap_sep = OrientedCapsule {
            start: [0.0, 0.32, 0.8],
            end: [0.0, 0.32, 1.2],
            radius: 0.05,
        };
        let r_sep = capsule_vs_ellipsoid(&cap_sep, &ell);
        assert!((r_sep.signed_distance_m - 0.04).abs() < 1e-3, "got {:?}", r_sep);
        assert_eq!(r_sep.penetration_mm, 0.0);

        // Touching at world Y = 0.23 + 0.05 = 0.28.
        let cap_touch = OrientedCapsule {
            start: [0.0, 0.28, 0.9],
            end: [0.0, 0.28, 1.1],
            radius: 0.05,
        };
        let r_touch = capsule_vs_ellipsoid(&cap_touch, &ell);
        assert!(r_touch.signed_distance_m.abs() < 1e-3, "got {:?}", r_touch);

        // Overlapping by 35 mm along +Y (center at 0.245, r=0.05).
        let cap_ov = OrientedCapsule {
            start: [0.0, 0.245, 0.9],
            end: [0.0, 0.245, 1.1],
            radius: 0.05,
        };
        let r_ov = capsule_vs_ellipsoid(&cap_ov, &ell);
        assert!((r_ov.penetration_mm - 35.0).abs() < 0.5, "got {:?}", r_ov);

        // Capsule centerline inside ellipsoid (center at 0.20 < 0.23, r=0.05 -> 30+50 = 80mm).
        let cap_in = OrientedCapsule {
            start: [0.0, 0.20, 1.0],
            end: [0.0, 0.20, 1.0],
            radius: 0.05,
        };
        let r_in = capsule_vs_ellipsoid(&cap_in, &ell);
        assert!((r_in.penetration_mm - 80.0).abs() < 0.5, "got {:?}", r_in);

        // Ellipsoid vs ellipsoid facing overlap by 50 mm.
        let ea = OrientedEllipsoid {
            center: [0.0, 0.0, 1.0],
            rotation: Quat::IDENTITY.to_array(),
            radii: [0.20, 0.15, 0.16],
        };
        let eb = OrientedEllipsoid {
            center: [0.0, 0.25, 1.0],
            rotation: Quat::IDENTITY.to_array(),
            radii: [0.20, 0.15, 0.16],
        };
        let ee = ellipsoid_vs_ellipsoid(&ea, &eb);
        assert!((ee.penetration_mm - 50.0).abs() < 0.5, "got {:?}", ee);
    }

    #[test]
    fn body_volume_flags_deliberate_chest_overlap_and_allows_pinned_hand_contact() {
        let heavy = SkeletonMetrics::preset_heavy();
        let avg = SkeletonMetrics::preset_average();

        // Initiator facing +Y at y=0; Target facing -Y at y=0.22 -> deliberate chest/belly overlap!
        let pose_a = evaluate_actor_rig_pose(
            "initiator",
            EntityHandle::new(1, 1),
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
            heavy,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        let pose_b = evaluate_actor_rig_pose(
            "target",
            EntityHandle::new(2, 1),
            TransformPod::from_glam(Vec3::new(0.0, 0.22, 0.0), Quat::IDENTITY),
            heavy,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        let vol_a = ActorBodyVolume::from_rig_pose(&pose_a, heavy);
        let vol_b = ActorBodyVolume::from_rig_pose(&pose_b, heavy);

        // Heavy belly center must be shifted forward (+Y for 180-deg rotated initiator, -Y for identity target).
        assert!(
            vol_b.belly.center[1] - 0.22 < -0.05,
            "heavy belly shifts toward -Y front relative to target root: {:?}",
            vol_b.belly.center
        );
        assert!(vol_a.belly.center[1] > 0.05, "rotated heavy belly shifts toward +Y");

        let overlaps = check_actor_pair_penetrations(&vol_a, &vol_b, &[]);
        assert!(
            overlaps.iter().any(|s| !s.expected && s.part_a == "belly" && s.part_b == "belly" && s.depth_mm > 50.0),
            "must flag severe heavy belly-to-belly overlap: {overlaps:?}"
        );

        // Now place actors cleanly apart (0.75 m) and pin initiator right hand onto target chest surface.
        let pose_b_far = evaluate_actor_rig_pose(
            "target",
            EntityHandle::new(2, 1),
            TransformPod::from_glam(Vec3::new(0.0, 0.75, 0.0), Quat::IDENTITY),
            avg,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        let vol_b_far = ActorBodyVolume::from_rig_pose(&pose_b_far, avg);
        let chest_front = [
            vol_b_far.chest.center[0],
            vol_b_far.chest.center[1] - vol_b_far.chest.radii[1] - 0.045,
            vol_b_far.chest.center[2],
        ];
        let pose_a_pin = evaluate_actor_rig_pose(
            "initiator",
            EntityHandle::new(1, 1),
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
            avg,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[(LimbSlot::RightHand, chest_front, [-0.2, -0.2, 1.2], 1.0)],
        );
        let vol_a_pin = ActorBodyVolume::from_rig_pose(&pose_a_pin, avg);
        let allow = vec![ExpectedContact {
            role_a: "initiator".into(),
            part_a: "r_hand".into(),
            role_b: "target".into(),
            part_b: "chest".into(),
            max_squish_mm: 40.0,
            allow_overlap: false,
            reason: "ik_pin".into(),
        }];
        let samples = check_actor_pair_penetrations(&vol_a_pin, &vol_b_far, &allow);
        assert!(
            samples.iter().all(|s| s.expected),
            "pinned hand contact should be allowlisted with zero unexpected torso penetration: {samples:?}"
        );
    }

    #[test]
    fn contact_rule_modes_control_penetration_allowlists_and_wildcards() {
        let heavy = SkeletonMetrics::preset_heavy();
        let pose_a = evaluate_actor_rig_pose(
            "initiator",
            EntityHandle::new(1, 1),
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
            heavy,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        let pose_b = evaluate_actor_rig_pose(
            "target",
            EntityHandle::new(2, 1),
            TransformPod::from_glam(Vec3::new(0.0, 0.22, 0.0), Quat::IDENTITY),
            heavy,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        let vol_a = ActorBodyVolume::from_rig_pose(&pose_a, heavy);
        let vol_b = ActorBodyVolume::from_rig_pose(&pose_b, heavy);

        // Inherited expected chest<->chest and pelvis<->pelvis entries:
        let mut expected = vec![
            ExpectedContact {
                role_a: "initiator".into(),
                part_a: "chest".into(),
                role_b: "target".into(),
                part_b: "chest".into(),
                max_squish_mm: 45.0,
                allow_overlap: false,
                reason: "inherited".into(),
            },
            ExpectedContact {
                role_a: "initiator".into(),
                part_a: "pelvis".into(),
                role_b: "target".into(),
                part_b: "pelvis".into(),
                max_squish_mm: 45.0,
                allow_overlap: false,
                reason: "inherited".into(),
            },
        ];

        // Profile sets wildcard AllowOverlap on chest <-> *; node overrides chest<->chest with Forbid,
        // belly<->belly with SurfaceContact(12mm), and keeps pelvis<->pelvis as AllowOverlap.
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "test:base".to_string(),
            ContactProfileSpec {
                rules: vec![
                    ContactRuleSpec {
                        part_a: "chest".into(),
                        part_b: "*".into(),
                        mode: ContactRuleMode::AllowOverlap,
                        max_depth_mm: None,
                    },
                    ContactRuleSpec {
                        part_a: "pelvis".into(),
                        part_b: "pelvis".into(),
                        mode: ContactRuleMode::AllowOverlap,
                        max_depth_mm: None,
                    },
                ],
            },
        );
        let node = NodeSpec {
            paired_hands: None,
            id: "n1".into(),
            duration_sec: 1.0,
            looping: false,
            posture_in: None,
            posture_out: None,
            postures: BTreeMap::new(),
            euphoria_stiffness: BTreeMap::new(),
            contact_anchor: None,
            contact_anchors: Vec::new(),
            contacts: Vec::new(),
            contact_profile: Some("base".into()),
            contact_rules: vec![
                ContactRuleSpec {
                    part_a: "chest".into(),
                    part_b: "chest".into(),
                    mode: ContactRuleMode::Forbid,
                    max_depth_mm: None,
                },
                ContactRuleSpec {
                    part_a: "belly".into(),
                    part_b: "belly".into(),
                    mode: ContactRuleMode::SurfaceContact,
                    max_depth_mm: Some(12.0),
                },
            ],
            clips: vec![],
            ik_pins: vec![],
            effectors: vec![],
            windows: vec![],
            keyframes: vec![],
            entry_match: crate::pose_match::EntryMatchMode::None,
            inertialize_half_life_sec: None,
            intensity_rate_range: None,
            foreplay_only: false,
            override_procedural_micro: false,
        };

        let rules = resolve_node_contact_rules(&node, &profiles, Some("test"));
        apply_contact_rules_to_expected(&rules, "initiator", "target", &mut expected);

        let samples = check_actor_pair_penetrations(&vol_a, &vol_b, &expected);
        let pelvis_s = samples
            .iter()
            .find(|s| s.part_a == "pelvis" && s.part_b == "pelvis")
            .expect("expected pelvis<->pelvis sample");
        assert!(pelvis_s.expected);
        assert!(
            !pelvis_s.allowed_squish_mm.is_finite() && pelvis_s.allowed_squish_mm.is_sign_positive(),
            "AllowOverlap must set allowed_squish_mm = f32::INFINITY, got {}",
            pelvis_s.allowed_squish_mm
        );

        let chest_s = samples
            .iter()
            .find(|s| s.part_a == "chest" && s.part_b == "chest")
            .expect("expected chest<->chest sample");
        assert!(
            !chest_s.expected && chest_s.allowed_squish_mm == 0.0,
            "Forbid must strip inherited allowance on chest<->chest: {chest_s:?}"
        );

        let belly_s = samples
            .iter()
            .find(|s| s.part_a == "belly" && s.part_b == "belly")
            .expect("expected belly<->belly sample");
        assert!(belly_s.expected);
        assert!(
            (belly_s.allowed_squish_mm - 12.0).abs() < 1e-4,
            "SurfaceContact must set allowed_squish_mm = 12.0, got {}",
            belly_s.allowed_squish_mm
        );
    }

    #[test]
    fn push_limb_pole_out_of_torso_reduces_forearm_vs_heavy_belly_penetration() {
        use backlot_bridge::{
            bones::{SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_UPPER_ARM},
            default_biped_bones,
        };

        let heavy = SkeletonMetrics::preset_heavy();
        let target_root = TransformPod::IDENTITY;
        let target_bones = default_biped_bones(target_root, heavy);
        let target_torso = build_actor_torso_ellipsoids(target_root, heavy, &target_bones);

        // Initiator facing target across the belly: right shoulder is at +X; reach across to
        // target's exterior -X flank with a downward/inward pole so the forearm clips the belly.
        let init_root =
            TransformPod::from_glam(Vec3::new(0.0, -0.35, 0.0), Quat::from_rotation_z(std::f32::consts::PI));
        let init_bones = default_biped_bones(init_root, heavy);
        let pos_of = |id: u16| -> Vec3 {
            init_bones
                .iter()
                .find_map(|&(bid, tf)| (bid == id).then_some(tf.position_vec3()))
                .unwrap()
        };
        let upper_world = pos_of(SKEL_R_UPPER_ARM);
        let mid_world = pos_of(SKEL_R_FOREARM);
        let end_world = pos_of(SKEL_R_HAND);
        let upper_len = (mid_world - upper_world).length();
        let lower_len = (end_world - mid_world).length();
        let forearm_r = ((heavy.effective_arm_radius_mm() as f32 / 1000.0).max(0.020) * 0.84).max(0.018);

        // Target cleanly outside the -X/-Y flank of the heavy belly within reach (< upper + lower).
        let target_world = Vec3::new(-0.26, -0.26, 1.08);
        // Initial pole pulling elbow downward/inward into the anterior face of the heavy belly.
        let initial_pole = Vec3::new(0.05, -0.30, 1.02);

        let initial_ik = solve_two_bone_ik(upper_world, target_world, initial_pole, upper_len, lower_len);
        let initial_cap = OrientedCapsule {
            start: initial_ik.mid_joint,
            end: initial_ik.end_effector,
            radius: forearm_r,
        };
        let initial_pen_mm = target_torso
            .iter()
            .map(|ell| capsule_vs_ellipsoid(&initial_cap, ell).penetration_mm)
            .fold(0.0f32, f32::max);
        assert!(
            initial_pen_mm > 15.0,
            "test setup must produce forearm-vs-heavy-belly penetration, got {initial_pen_mm:.1}mm"
        );

        let pushed_pole = push_limb_pole_out_of_torso(
            upper_world,
            target_world,
            initial_pole,
            upper_len,
            lower_len,
            forearm_r,
            &target_torso,
        );
        assert!(pushed_pole.is_finite());

        let pushed_ik = solve_two_bone_ik(upper_world, target_world, pushed_pole, upper_len, lower_len);
        assert!(!pushed_ik.pole_flip_detected);
        let pushed_cap = OrientedCapsule {
            start: pushed_ik.mid_joint,
            end: pushed_ik.end_effector,
            radius: forearm_r,
        };
        let pushed_pen_mm = target_torso
            .iter()
            .map(|ell| capsule_vs_ellipsoid(&pushed_cap, ell).penetration_mm)
            .fold(0.0f32, f32::max);
        assert!(
            pushed_pen_mm < initial_pen_mm * 0.5 && pushed_pen_mm < 15.0,
            "2-iteration capsule pushout must clear wrapping forearm around heavy belly: initial={initial_pen_mm:.1}mm -> pushed={pushed_pen_mm:.1}mm"
        );
    }
}
