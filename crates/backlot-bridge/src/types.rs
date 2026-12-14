use bitflags::bitflags;
use crate::{calibration::CalibratedHandGeometry, perception::WorldPerceptionSnapshot};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

pub type TickId = u64;
pub type InternedId = u64;
pub type RegionId = InternedId;
pub type AnimDictHash = u64;
pub type AnimClipHash = u64;
pub type SceneInstanceId = u64;
pub type SkeletonHash = u64;

/// Deterministic 64-bit FNV-1a hash used for canonical UTF-8 keys across DLL boundaries.
pub const fn hash_canonical_str(s: &str) -> InternedId {
    let bytes = s.as_bytes();
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x00000100000001b3);
        i += 1;
    }
    hash
}

const CLIP_WB_IK_ASSIST: InternedId = hash_canonical_str("__backlot_wb_ik_assist:clip");
const CLIP_CORRIDOR_HEAD_AIM: InternedId = hash_canonical_str("__backlot_corridor_head_aim:clip");
const CLIP_CORRIDOR_PELVIS_AIM: InternedId =
    hash_canonical_str("__backlot_corridor_pelvis_aim:clip");
const CLIP_CORRIDOR_TORSO_AIM: InternedId = hash_canonical_str("__backlot_corridor_torso_aim:clip");
const CLIP_CORRIDOR_CONTACT_SYNTH: InternedId =
    hash_canonical_str("__backlot_corridor_contact_synth:clip");
const CLIP_CORRIDOR_CHAIN: InternedId = hash_canonical_str("__backlot_corridor_chain:clip");
const CLIP_REACTIVE_DRIVERS: InternedId = hash_canonical_str("__backlot_reactive_drivers:clip");
const CLIP_CONTACT_DRIVERS: InternedId = hash_canonical_str("__backlot_contact_drivers:clip");
const CLIP_SPRING_BONES: InternedId = hash_canonical_str("__backlot_spring_bones:clip");
const CLIP_CONTACT_SYNTH: InternedId = hash_canonical_str("__backlot_contact_synth:clip");
const CLIP_SUBTLE_CONTACT: InternedId = hash_canonical_str("__backlot_subtle_contact:clip");
const CLIP_SPATIAL_GRAPH: InternedId = hash_canonical_str("__backlot_spatial_graph:clip");
const CLIP_SPATIAL_GRAPH_FINGERS: InternedId =
    hash_canonical_str("__backlot_spatial_graph_fingers:clip");

/// Canonical clip/mask identifiers for Epic #34 Phase 2 Stage-1 pre-expression XPBD/PBIK
/// `island_solver` overrides (routed strictly to `PostAnimPreSkinning` BEFORE RAGE `.yed`!).
pub const PRE_EXPR_IK_CLIP_NAME: &str = "__backlot_pre_expr_ik:clip";
pub const PRE_EXPR_IK_MASK_NAME: &str = "__backlot_pre_expr_ik";
pub const PRE_EXPR_IK_CLIP_HASH: InternedId = hash_canonical_str(PRE_EXPR_IK_CLIP_NAME);
pub const PRE_EXPR_IK_MASK_HASH: InternedId = hash_canonical_str(PRE_EXPR_IK_MASK_NAME);

/// Returns `true` when `clip_hash` is Backlot's Stage-1 pre-expression XPBD/PBIK override layer.
pub const fn is_pre_expr_ik_clip_hash(clip_hash: InternedId) -> bool {
    clip_hash == PRE_EXPR_IK_CLIP_HASH
}

/// Returns `true` when `clip_hash` identifies a closed-loop procedural pose layer whose
/// overrides are computed from live skeleton state and must not feed back into pre-IK capture.
pub const fn is_closed_loop_procedural_clip_hash(clip_hash: InternedId) -> bool {
    matches!(
        clip_hash,
        CLIP_WB_IK_ASSIST
            | CLIP_CORRIDOR_HEAD_AIM
            | CLIP_CORRIDOR_PELVIS_AIM
            | CLIP_CORRIDOR_TORSO_AIM
            | CLIP_CORRIDOR_CONTACT_SYNTH
            | CLIP_CORRIDOR_CHAIN
            | CLIP_REACTIVE_DRIVERS
            | CLIP_CONTACT_DRIVERS
            | CLIP_SPRING_BONES
            | CLIP_CONTACT_SYNTH
            | CLIP_SUBTLE_CONTACT
            | CLIP_SPATIAL_GRAPH
            | CLIP_SPATIAL_GRAPH_FINGERS
    )
}

/// Standard RAGE Jenkins One-At-A-Time (JOAAT) 32-bit lowercase hash for native anim dicts/assets.
pub const fn joaat(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut hash: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let lower = if b >= b'A' && b <= b'Z' { b + 32 } else { b };
        hash = hash.wrapping_add(lower as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash
}

/// Quantize a millimeter measurement into 5 mm buckets to prevent cache thrashing
/// from sub-millimeter animation/breathing jitter.
pub const fn quantize_mm_5(mm: u16) -> u16 {
    (mm.saturating_add(2) / 5) * 5
}

/// Generational entity handle preventing use-after-recycle bugs in RAGE entity pools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[repr(C)]
pub struct EntityHandle {
    pub raw: u32,
    pub gen: u32,
}

impl EntityHandle {
    pub const INVALID: Self = Self { raw: 0, gen: 0 };

    pub const fn new(raw: u32, gen: u32) -> Self {
        Self { raw, gen }
    }

    pub const fn is_valid(self) -> bool {
        self.raw != 0
    }
}

/// FFI-safe POD transform avoiding 16-byte SIMD alignment pitfalls across DLL boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[repr(C)]
pub struct TransformPod {
    pub position: [f32; 3],
    pub rotation: [f32; 4], // xyzw quaternion
}

impl Default for TransformPod {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl TransformPod {
    pub const IDENTITY: Self = Self {
        position: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };

    pub fn from_glam(position: Vec3, rotation: Quat) -> Self {
        Self {
            position: position.to_array(),
            rotation: rotation.to_array(),
        }
    }

    pub fn position_vec3(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    pub fn rotation_quat(&self) -> Quat {
        let q = Quat::from_xyzw(
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
            self.rotation[3],
        );
        if q.is_finite() && q.length_squared() > 1e-8 {
            q.normalize()
        } else {
            Quat::IDENTITY
        }
    }
}

/// High-level body build preset used to scale regional body volumes for retargeting & Studio preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyBuild {
    Skinny,
    #[default]
    Average,
    Muscular,
    Heavy,
}

impl BodyBuild {
    pub fn parse_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "skinny" | "slim" => Some(Self::Skinny),
            "average" | "avg" | "normal" => Some(Self::Average),
            "muscular" | "athletic" | "buff" => Some(Self::Muscular),
            "heavy" | "large" | "bulky" | "plus" => Some(Self::Heavy),
            _ => None,
        }
    }
}

/// Live skeleton measurements quantized to 5 mm buckets for stable proportion-pair caching.
/// Includes regional body-volume dimensions (chest, belly, pelvis, limbs) so multi-actor
/// scenes adapt automatically to skinny, muscular, and heavy meshes without manual per-body clips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SkeletonMetrics {
    pub pelvis_height_mm: u16,
    pub shoulder_height_mm: u16,
    /// Acromion-to-acromion shoulder breadth (5 mm quantized).
    #[serde(default)]
    pub shoulder_width_mm: u16,
    pub arm_span_mm: u16,
    pub upper_leg_mm: u16,
    pub lower_leg_mm: u16,
    pub heel_offset_mm: u16,
    /// Front-to-back torso/jacket clearance depth (5 mm quantized) for clip-free contact.
    #[serde(default)]
    pub torso_depth_mm: u16,
    /// Front-to-back upper-chest depth at `SKEL_Spine2`/`SKEL_Spine3` (5 mm quantized).
    #[serde(default)]
    pub chest_depth_mm: u16,
    /// Side-to-side chest/torso breadth (5 mm quantized).
    #[serde(default)]
    pub chest_width_mm: u16,
    /// Front (`-Y`) chest directional radius from spine centerline (5 mm quantized).
    #[serde(default)]
    pub chest_anterior_mm: u16,
    /// Rear (`+Y`) chest directional radius from spine centerline (5 mm quantized).
    #[serde(default)]
    pub chest_posterior_mm: u16,
    /// Front-to-back abdomen depth at `SKEL_Spine0`/`SKEL_Spine1` (5 mm quantized).
    #[serde(default)]
    pub belly_depth_mm: u16,
    /// Side-to-side waist breadth (5 mm quantized).
    #[serde(default)]
    pub waist_width_mm: u16,
    /// Front (`-Y`) abdomen directional radius from spine centerline (5 mm quantized).
    #[serde(default)]
    pub belly_anterior_mm: u16,
    /// Rear (`+Y`) abdomen directional radius from spine centerline (5 mm quantized).
    #[serde(default)]
    pub belly_posterior_mm: u16,
    /// Front-to-back pelvis/glute depth at `SKEL_Pelvis` (5 mm quantized).
    #[serde(default)]
    pub pelvis_depth_mm: u16,
    /// Side-to-side hip breadth (5 mm quantized).
    #[serde(default)]
    pub hip_width_mm: u16,
    /// Front (`-Y`) pelvis directional radius from spine centerline (5 mm quantized).
    #[serde(default)]
    pub pelvis_anterior_mm: u16,
    /// Rear (`+Y`) pelvis/glute directional radius from spine centerline (5 mm quantized).
    #[serde(default)]
    pub pelvis_posterior_mm: u16,
    /// Average arm/thigh cross-sectional radius (5 mm quantized).
    #[serde(default)]
    pub limb_radius_mm: u16,
    /// Upper-arm/forearm cross-sectional radius (5 mm quantized).
    #[serde(default)]
    pub arm_radius_mm: u16,
    /// Thigh cross-sectional radius (5 mm quantized).
    #[serde(default)]
    pub thigh_radius_mm: u16,
    pub hash: SkeletonHash,
}

impl SkeletonMetrics {
    pub fn from_measurements_mm(
        pelvis_height_mm: u16,
        shoulder_height_mm: u16,
        arm_span_mm: u16,
        upper_leg_mm: u16,
        lower_leg_mm: u16,
        heel_offset_mm: u16,
    ) -> Self {
        let q_pelvis = quantize_mm_5(pelvis_height_mm);
        let q_shoulder = quantize_mm_5(shoulder_height_mm);
        let q_arm = quantize_mm_5(arm_span_mm);
        let q_upper_leg = quantize_mm_5(upper_leg_mm);
        let q_lower_leg = quantize_mm_5(lower_leg_mm);
        let q_heel = quantize_mm_5(heel_offset_mm);

        let sh = q_shoulder as f32;
        let q_shoulder_width = quantize_mm_5((sh * 0.275) as u16);
        let q_chest_depth = quantize_mm_5((sh * 0.145) as u16);
        let q_chest_width = quantize_mm_5((sh * 0.245) as u16);
        let q_chest_anterior = quantize_mm_5(((q_chest_depth as f32) * 0.55) as u16);
        let q_chest_posterior = q_chest_depth.saturating_sub(q_chest_anterior);
        let q_belly_depth = quantize_mm_5((sh * 0.140) as u16);
        let q_waist_width = quantize_mm_5((sh * 0.215) as u16);
        let q_belly_anterior = quantize_mm_5(((q_belly_depth as f32) * 0.55) as u16);
        let q_belly_posterior = q_belly_depth.saturating_sub(q_belly_anterior);
        let q_pelvis_depth = quantize_mm_5((sh * 0.145) as u16);
        let q_hip_width = quantize_mm_5((sh * 0.235) as u16);
        let q_pelvis_anterior = quantize_mm_5(((q_pelvis_depth as f32) * 0.45) as u16);
        let q_pelvis_posterior = q_pelvis_depth.saturating_sub(q_pelvis_anterior);
        let q_arm_radius = quantize_mm_5((sh * 0.030) as u16);
        let q_thigh_radius = quantize_mm_5((sh * 0.054) as u16);
        let q_limb_radius = quantize_mm_5(((q_arm_radius as u32 + q_thigh_radius as u32) / 2) as u16);
        let q_torso = q_chest_depth.max(q_belly_depth);

        let mut metrics = Self {
            pelvis_height_mm: q_pelvis,
            shoulder_height_mm: q_shoulder,
            shoulder_width_mm: q_shoulder_width,
            arm_span_mm: q_arm,
            upper_leg_mm: q_upper_leg,
            lower_leg_mm: q_lower_leg,
            heel_offset_mm: q_heel,
            torso_depth_mm: q_torso,
            chest_depth_mm: q_chest_depth,
            chest_width_mm: q_chest_width,
            chest_anterior_mm: q_chest_anterior,
            chest_posterior_mm: q_chest_posterior,
            belly_depth_mm: q_belly_depth,
            waist_width_mm: q_waist_width,
            belly_anterior_mm: q_belly_anterior,
            belly_posterior_mm: q_belly_posterior,
            pelvis_depth_mm: q_pelvis_depth,
            hip_width_mm: q_hip_width,
            pelvis_anterior_mm: q_pelvis_anterior,
            pelvis_posterior_mm: q_pelvis_posterior,
            limb_radius_mm: q_limb_radius,
            arm_radius_mm: q_arm_radius,
            thigh_radius_mm: q_thigh_radius,
            hash: 0,
        };
        metrics.recompute_hash();
        metrics
    }

    /// Override torso/clothing depth (5 mm quantized), scaling `chest_depth_mm` and
    /// `belly_depth_mm` proportionally instead of clobbering their relative ratio,
    /// and recompute the cache hash.
    pub fn with_torso_depth_mm(mut self, torso_depth_mm: u16) -> Self {
        let q = quantize_mm_5(torso_depth_mm);
        let prev_max = self
            .torso_depth_mm
            .max(self.chest_depth_mm)
            .max(self.belly_depth_mm);
        if q == 0 {
            self.chest_depth_mm = 0;
            self.belly_depth_mm = 0;
            self.chest_anterior_mm = 0;
            self.chest_posterior_mm = 0;
            self.belly_anterior_mm = 0;
            self.belly_posterior_mm = 0;
        } else if prev_max > 0 {
            let scale = q as f32 / prev_max as f32;
            self.chest_depth_mm = if self.chest_depth_mm > 0 {
                quantize_mm_5(((self.chest_depth_mm as f32) * scale).round().clamp(0.0, u16::MAX as f32) as u16)
            } else {
                q
            };
            self.belly_depth_mm = if self.belly_depth_mm > 0 {
                quantize_mm_5(((self.belly_depth_mm as f32) * scale).round().clamp(0.0, u16::MAX as f32) as u16)
            } else {
                q
            };
            let chest_ratio = if self.chest_anterior_mm + self.chest_posterior_mm > 0 {
                self.chest_anterior_mm as f32 / (self.chest_anterior_mm + self.chest_posterior_mm) as f32
            } else {
                0.55
            };
            self.chest_anterior_mm = quantize_mm_5(((self.chest_depth_mm as f32) * chest_ratio) as u16)
                .min(self.chest_depth_mm);
            self.chest_posterior_mm = self.chest_depth_mm.saturating_sub(self.chest_anterior_mm);

            let belly_ratio = if self.belly_anterior_mm + self.belly_posterior_mm > 0 {
                self.belly_anterior_mm as f32 / (self.belly_anterior_mm + self.belly_posterior_mm) as f32
            } else {
                0.55
            };
            self.belly_anterior_mm = quantize_mm_5(((self.belly_depth_mm as f32) * belly_ratio) as u16)
                .min(self.belly_depth_mm);
            self.belly_posterior_mm = self.belly_depth_mm.saturating_sub(self.belly_anterior_mm);
        } else {
            self.chest_depth_mm = q;
            self.belly_depth_mm = q;
            self.chest_anterior_mm = quantize_mm_5(((q as f32) * 0.55) as u16).min(q);
            self.chest_posterior_mm = q.saturating_sub(self.chest_anterior_mm);
            self.belly_anterior_mm = quantize_mm_5(((q as f32) * 0.55) as u16).min(q);
            self.belly_posterior_mm = q.saturating_sub(self.belly_anterior_mm);
        }
        self.torso_depth_mm = q;
        self.recompute_hash();
        self
    }

    /// Set exact measured regional body volumes (e.g. from RAGE 9 ped bounds / mesh scan).
    #[allow(clippy::too_many_arguments)]
    pub fn with_regional_volumes_mm(
        mut self,
        chest_depth_mm: u16,
        chest_width_mm: u16,
        belly_depth_mm: u16,
        waist_width_mm: u16,
        pelvis_depth_mm: u16,
        hip_width_mm: u16,
        limb_radius_mm: u16,
    ) -> Self {
        self.chest_depth_mm = quantize_mm_5(chest_depth_mm);
        self.chest_width_mm = quantize_mm_5(chest_width_mm);
        self.chest_anterior_mm = quantize_mm_5(((self.chest_depth_mm as f32) * 0.55) as u16)
            .min(self.chest_depth_mm);
        self.chest_posterior_mm = self.chest_depth_mm.saturating_sub(self.chest_anterior_mm);
        self.belly_depth_mm = quantize_mm_5(belly_depth_mm);
        self.waist_width_mm = quantize_mm_5(waist_width_mm);
        self.belly_anterior_mm = quantize_mm_5(((self.belly_depth_mm as f32) * 0.55) as u16)
            .min(self.belly_depth_mm);
        self.belly_posterior_mm = self.belly_depth_mm.saturating_sub(self.belly_anterior_mm);
        self.pelvis_depth_mm = quantize_mm_5(pelvis_depth_mm);
        self.hip_width_mm = quantize_mm_5(hip_width_mm);
        self.pelvis_anterior_mm = quantize_mm_5(((self.pelvis_depth_mm as f32) * 0.45) as u16)
            .min(self.pelvis_depth_mm);
        self.pelvis_posterior_mm = self.pelvis_depth_mm.saturating_sub(self.pelvis_anterior_mm);
        self.limb_radius_mm = quantize_mm_5(limb_radius_mm);
        self.arm_radius_mm = quantize_mm_5(((limb_radius_mm as f32) * 0.72) as u16);
        self.thigh_radius_mm = quantize_mm_5(((limb_radius_mm as f32) * 1.28) as u16);
        self.torso_depth_mm = self.chest_depth_mm.max(self.belly_depth_mm);
        self.recompute_hash();
        self
    }

    /// Set distinct arm and thigh cross-sectional radii (5 mm quantized), keeping `limb_radius_mm`
    /// synchronized as their average for backward compatibility.
    pub fn with_limb_radii_mm(mut self, arm_radius_mm: u16, thigh_radius_mm: u16) -> Self {
        self.arm_radius_mm = quantize_mm_5(arm_radius_mm);
        self.thigh_radius_mm = quantize_mm_5(thigh_radius_mm);
        self.limb_radius_mm =
            quantize_mm_5(((self.arm_radius_mm as u32 + self.thigh_radius_mm as u32) / 2) as u16);
        self.recompute_hash();
        self
    }

    /// Scale regional body volumes from the rig's height using a canonical `BodyBuild` profile.
    pub fn with_body_build(self, build: BodyBuild) -> Self {
        let sh = self.shoulder_height_mm as f32;
        let (cd, cw, bd, ww, pd, hw, ar, tr) = match build {
            BodyBuild::Skinny => (0.115, 0.210, 0.105, 0.180, 0.115, 0.200, 0.023, 0.041),
            BodyBuild::Average => (0.145, 0.245, 0.140, 0.215, 0.145, 0.235, 0.030, 0.054),
            BodyBuild::Muscular => (0.180, 0.295, 0.135, 0.230, 0.155, 0.250, 0.042, 0.068),
            BodyBuild::Heavy => (0.205, 0.310, 0.245, 0.315, 0.215, 0.315, 0.044, 0.076),
        };
        let lr = (ar + tr) * 0.5;
        self.with_regional_volumes_mm(
            (sh * cd) as u16,
            (sh * cw) as u16,
            (sh * bd) as u16,
            (sh * ww) as u16,
            (sh * pd) as u16,
            (sh * hw) as u16,
            (sh * lr) as u16,
        )
        .with_limb_radii_mm((sh * ar) as u16, (sh * tr) as u16)
    }

    /// Effective arm cross-sectional radius (mm), falling back cleanly when `arm_radius_mm` is 0.
    pub fn effective_arm_radius_mm(&self) -> u16 {
        if self.arm_radius_mm > 0 {
            self.arm_radius_mm
        } else if self.limb_radius_mm > 0 {
            quantize_mm_5((self.limb_radius_mm as f32 * 0.72) as u16).max(20)
        } else {
            45
        }
    }

    /// Effective thigh cross-sectional radius (mm), falling back cleanly when `thigh_radius_mm` is 0.
    pub fn effective_thigh_radius_mm(&self) -> u16 {
        if self.thigh_radius_mm > 0 {
            self.thigh_radius_mm
        } else if self.limb_radius_mm > 0 {
            quantize_mm_5((self.limb_radius_mm as f32 * 1.28) as u16).max(35)
        } else {
            80
        }
    }

    /// Effective front-to-back body depth (mm) for a given canonical bone name,
    /// falling back gracefully to `torso_depth_mm` when regional fields are unpopulated.
    pub fn region_depth_mm(&self, bone_name: Option<&str>) -> u16 {
        let fallback = if self.torso_depth_mm > 0 {
            self.torso_depth_mm
        } else {
            210
        };
        let nonzero = |v: u16| if v > 0 { v } else { fallback };
        match bone_name {
            Some("SKEL_Spine2" | "SKEL_Spine3" | "SKEL_L_Clavicle" | "SKEL_R_Clavicle") => {
                nonzero(self.chest_depth_mm)
            }
            Some("SKEL_Spine0" | "SKEL_Spine1") => nonzero(self.belly_depth_mm),
            Some("SKEL_Pelvis") => nonzero(self.pelvis_depth_mm),
            Some("SKEL_Head" | "SKEL_Neck_1") => 185,
            Some(b) if b.starts_with("FACIAL_") => 185,
            Some(
                "SKEL_L_UpperArm"
                | "SKEL_L_Forearm"
                | "SKEL_L_Hand"
                | "SKEL_R_UpperArm"
                | "SKEL_R_Forearm"
                | "SKEL_R_Hand",
            ) => self.effective_arm_radius_mm().saturating_mul(2),
            Some(b)
                if b.starts_with("SKEL_L_Finger") || b.starts_with("SKEL_R_Finger") =>
            {
                self.effective_arm_radius_mm().saturating_mul(2)
            }
            Some(
                "SKEL_L_Thigh"
                | "SKEL_L_Calf"
                | "SKEL_L_Foot"
                | "SKEL_R_Thigh"
                | "SKEL_R_Calf"
                | "SKEL_R_Foot",
            ) => self.effective_thigh_radius_mm().saturating_mul(2),
            _ => fallback,
        }
    }

    /// Distance (mm) from the bone centerline to the front (`-Y`) skin surface for `bone_name`,
    /// reflecting anatomical spine placement (~30% from back, ~70% from front at baseline,
    /// with ~80% anterior / ~20% posterior belly growth on `Heavy` builds).
    pub fn region_anterior_mm(&self, bone_name: Option<&str>) -> u16 {
        let total = self.region_depth_mm(bone_name) as f32;
        let sh = if self.shoulder_height_mm > 0 {
            self.shoulder_height_mm as f32
        } else {
            1460.0
        };
        let ant = match bone_name {
            Some("SKEL_Spine0" | "SKEL_Spine1") => {
                let base = (sh * 0.140).min(total);
                let excess = (total - base).max(0.0);
                (0.70 * base + 0.80 * excess).round()
            }
            Some("SKEL_Spine2" | "SKEL_Spine3" | "SKEL_L_Clavicle" | "SKEL_R_Clavicle") => {
                let base = (sh * 0.145).min(total);
                let excess = (total - base).max(0.0);
                (0.70 * base + 0.75 * excess).round()
            }
            Some("SKEL_Pelvis") => (total * 0.55).round(),
            Some("SKEL_Head" | "SKEL_Neck_1") => (total * 0.60).round(),
            Some(b) if b.starts_with("FACIAL_") => (total * 0.60).round(),
            Some(
                "SKEL_L_UpperArm"
                | "SKEL_L_Forearm"
                | "SKEL_L_Hand"
                | "SKEL_R_UpperArm"
                | "SKEL_R_Forearm"
                | "SKEL_R_Hand"
                | "SKEL_L_Thigh"
                | "SKEL_L_Calf"
                | "SKEL_L_Foot"
                | "SKEL_R_Thigh"
                | "SKEL_R_Calf"
                | "SKEL_R_Foot",
            ) => (total * 0.50).round(),
            Some(b)
                if b.starts_with("SKEL_L_Finger") || b.starts_with("SKEL_R_Finger") =>
            {
                (total * 0.50).round()
            }
            _ => (total * 0.70).round(),
        };
        ant.clamp(0.0, total) as u16
    }

    /// Distance (mm) from the bone centerline to the rear (`+Y`) skin surface for `bone_name`.
    /// Always satisfies `region_anterior_mm(b) + region_posterior_mm(b) == region_depth_mm(b)`.
    pub fn region_posterior_mm(&self, bone_name: Option<&str>) -> u16 {
        let total = self.region_depth_mm(bone_name);
        total.saturating_sub(self.region_anterior_mm(bone_name))
    }

    /// Effective side-to-side body width (mm) for a given canonical bone name.
    pub fn region_width_mm(&self, bone_name: Option<&str>) -> u16 {
        let fallback = if self.chest_width_mm > 0 {
            self.chest_width_mm
        } else {
            360
        };
        let nonzero = |v: u16| if v > 0 { v } else { fallback };
        match bone_name {
            Some("SKEL_Spine2" | "SKEL_Spine3" | "SKEL_L_Clavicle" | "SKEL_R_Clavicle") => {
                nonzero(self.chest_width_mm)
            }
            Some("SKEL_Spine0" | "SKEL_Spine1") => nonzero(self.waist_width_mm),
            Some("SKEL_Pelvis") => nonzero(self.hip_width_mm),
            Some("SKEL_Head" | "SKEL_Neck_1") => 160,
            Some(b) if b.starts_with("FACIAL_") => 160,
            Some(
                "SKEL_L_UpperArm"
                | "SKEL_L_Forearm"
                | "SKEL_L_Hand"
                | "SKEL_R_UpperArm"
                | "SKEL_R_Forearm"
                | "SKEL_R_Hand",
            ) => self.effective_arm_radius_mm().saturating_mul(2),
            Some(b)
                if b.starts_with("SKEL_L_Finger") || b.starts_with("SKEL_R_Finger") =>
            {
                self.effective_arm_radius_mm().saturating_mul(2)
            }
            Some(
                "SKEL_L_Thigh"
                | "SKEL_L_Calf"
                | "SKEL_L_Foot"
                | "SKEL_R_Thigh"
                | "SKEL_R_Calf"
                | "SKEL_R_Foot",
            ) => self.effective_thigh_radius_mm().saturating_mul(2),
            _ => fallback,
        }
    }

    pub fn recompute_hash(&mut self) {
        self.hash = Self::compute_hash([
            self.pelvis_height_mm,
            self.shoulder_height_mm,
            self.shoulder_width_mm,
            self.arm_span_mm,
            self.upper_leg_mm,
            self.lower_leg_mm,
            self.heel_offset_mm,
            self.torso_depth_mm,
            self.chest_depth_mm,
            self.chest_width_mm,
            self.chest_anterior_mm,
            self.chest_posterior_mm,
            self.belly_depth_mm,
            self.waist_width_mm,
            self.belly_anterior_mm,
            self.belly_posterior_mm,
            self.pelvis_depth_mm,
            self.hip_width_mm,
            self.pelvis_anterior_mm,
            self.pelvis_posterior_mm,
            self.limb_radius_mm,
            self.arm_radius_mm,
            self.thigh_radius_mm,
        ]);
    }

    const fn compute_hash(values: [u16; 23]) -> SkeletonHash {
        let mut h: u64 = 0xcbf29ce484222325;
        let mut i = 0;
        while i < values.len() {
            let bytes = values[i].to_le_bytes();
            h ^= bytes[0] as u64;
            h = h.wrapping_mul(0x00000100000001b3);
            h ^= bytes[1] as u64;
            h = h.wrapping_mul(0x00000100000001b3);
            i += 1;
        }
        h
    }

    /// Debug preset approximating a 5'0" (152 cm) humanoid rig.
    pub fn preset_5ft0() -> Self {
        Self::from_measurements_mm(820, 1250, 1500, 390, 380, 20)
    }

    /// Debug preset approximating a 5'10" (178 cm) average humanoid rig.
    pub fn preset_average() -> Self {
        Self::from_measurements_mm(950, 1460, 1780, 450, 440, 25)
    }

    /// Debug preset approximating a 6'5" (196 cm) tall humanoid rig.
    pub fn preset_6ft5() -> Self {
        Self::from_measurements_mm(1060, 1620, 1980, 505, 495, 30)
    }

    /// Debug preset approximating a 5'8" (173 cm) skinny humanoid rig.
    pub fn preset_skinny() -> Self {
        Self::from_measurements_mm(920, 1420, 1730, 440, 430, 20).with_body_build(BodyBuild::Skinny)
    }

    /// Debug preset approximating a 6'2" (188 cm) muscular humanoid rig.
    pub fn preset_muscular() -> Self {
        Self::from_measurements_mm(1005, 1550, 1910, 480, 470, 25)
            .with_body_build(BodyBuild::Muscular)
    }

    /// Debug preset approximating a 5'11" (180 cm) heavy humanoid rig.
    pub fn preset_heavy() -> Self {
        Self::from_measurements_mm(955, 1480, 1800, 455, 445, 25).with_body_build(BodyBuild::Heavy)
    }

    /// Dynamically derive `SkeletonMetrics` (heights, limb lengths, heel offset, and scaled
    /// regional depths/widths) from live world-space `crSkeleton` bone transforms.
    ///
    /// Missing or non-finite bones fall back cleanly to `SkeletonMetrics::preset_average()`.
    /// All outputs are quantized to `5 mm` buckets with a refreshed `hash`, without mutating
    /// any uniform mesh scale.
    pub fn from_live_world_bones(root: TransformPod, bones: &[(u16, TransformPod)]) -> Self {
        let avg = Self::preset_average();
        if bones.is_empty() {
            return avg;
        }

        let rp = root.position_vec3();
        let root_pos = if rp.is_finite() { rp } else { Vec3::ZERO };
        let inv_root_rot = root.rotation_quat().inverse();

        let local_pos = |bone_id: u16| -> Option<Vec3> {
            bones.iter().find_map(|&(id, tf)| {
                if id == bone_id {
                    let p = tf.position_vec3();
                    p.is_finite().then(|| inv_root_rot * (p - root_pos))
                } else {
                    None
                }
            })
        };

        let to_mm = |meters: f32| -> u16 {
            (meters * 1000.0).round().clamp(0.0, u16::MAX as f32) as u16
        };

        let pelvis_height_mm = local_pos(crate::bones::SKEL_PELVIS)
            .map(|p| to_mm(p.z.max(0.0)))
            .filter(|&v| v > 0)
            .unwrap_or(avg.pelvis_height_mm);

        let shoulder_z_samples: Vec<f32> = [
            crate::bones::SKEL_SPINE3,
            crate::bones::SKEL_L_UPPER_ARM,
            crate::bones::SKEL_R_UPPER_ARM,
        ]
        .into_iter()
        .filter_map(|id| local_pos(id).map(|p| p.z))
        .collect();
        let shoulder_height_mm = if !shoulder_z_samples.is_empty() {
            let mean_z =
                shoulder_z_samples.iter().sum::<f32>() / shoulder_z_samples.len() as f32;
            let mm = to_mm(mean_z.max(0.0));
            if mm > 0 {
                mm
            } else {
                avg.shoulder_height_mm
            }
        } else {
            avg.shoulder_height_mm
        };

        let l_ua = local_pos(crate::bones::SKEL_L_UPPER_ARM);
        let l_fa = local_pos(crate::bones::SKEL_L_FOREARM);
        let l_hand = local_pos(crate::bones::SKEL_L_HAND);
        let r_ua = local_pos(crate::bones::SKEL_R_UPPER_ARM);
        let r_fa = local_pos(crate::bones::SKEL_R_FOREARM);
        let r_hand = local_pos(crate::bones::SKEL_R_HAND);

        let left_arm_len = match (l_ua, l_fa, l_hand) {
            (Some(ua), Some(fa), Some(h)) => Some(ua.distance(fa) + fa.distance(h)),
            _ => None,
        };
        let right_arm_len = match (r_ua, r_fa, r_hand) {
            (Some(ua), Some(fa), Some(h)) => Some(ua.distance(fa) + fa.distance(h)),
            _ => None,
        };
        let shoulder_width = match (l_ua, r_ua) {
            (Some(l), Some(r)) => Some(l.distance(r)),
            _ => None,
        };
        let arm_span_mm = match (shoulder_width, left_arm_len, right_arm_len) {
            (Some(sw), Some(la), Some(ra)) => to_mm((sw + la + ra) / 0.95).max(1),
            (Some(sw), Some(arm), None) | (Some(sw), None, Some(arm)) => {
                to_mm((sw + 2.0 * arm) / 0.95).max(1)
            }
            _ => avg.arm_span_mm,
        };

        let l_thigh = local_pos(crate::bones::SKEL_L_THIGH);
        let l_calf = local_pos(crate::bones::SKEL_L_CALF);
        let l_foot = local_pos(crate::bones::SKEL_L_FOOT);
        let r_thigh = local_pos(crate::bones::SKEL_R_THIGH);
        let r_calf = local_pos(crate::bones::SKEL_R_CALF);
        let r_foot = local_pos(crate::bones::SKEL_R_FOOT);

        let upper_leg_samples: Vec<f32> = [
            l_thigh.zip(l_calf).map(|(t, c)| t.distance(c)),
            r_thigh.zip(r_calf).map(|(t, c)| t.distance(c)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let upper_leg_mm = if !upper_leg_samples.is_empty() {
            let mm = to_mm(upper_leg_samples.iter().sum::<f32>() / upper_leg_samples.len() as f32);
            if mm > 0 { mm } else { avg.upper_leg_mm }
        } else {
            avg.upper_leg_mm
        };

        let lower_leg_samples: Vec<f32> = [
            l_calf.zip(l_foot).map(|(c, f)| c.distance(f)),
            r_calf.zip(r_foot).map(|(c, f)| c.distance(f)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let lower_leg_mm = if !lower_leg_samples.is_empty() {
            let mm = to_mm(lower_leg_samples.iter().sum::<f32>() / lower_leg_samples.len() as f32);
            if mm > 0 { mm } else { avg.lower_leg_mm }
        } else {
            avg.lower_leg_mm
        };

        let heel_samples: Vec<f32> = [l_foot.map(|f| f.z), r_foot.map(|f| f.z)]
            .into_iter()
            .flatten()
            .collect();
        let heel_offset_mm = if !heel_samples.is_empty() {
            to_mm((heel_samples.iter().sum::<f32>() / heel_samples.len() as f32).max(0.0))
        } else {
            avg.heel_offset_mm
        };

        Self::from_measurements_mm(
            pelvis_height_mm,
            shoulder_height_mm,
            arm_span_mm,
            upper_leg_mm,
            lower_leg_mm,
            heel_offset_mm,
        )
    }

    /// Derive pose-invariant `SkeletonMetrics` purely from rest-pose object-space bone
    /// positions (`(canonical_bone_id, [x, y, z])`) and live skeleton scale `skel_scale`,
    /// completely independent of transient crouch/sit/emote/ragdoll animations.
    ///
    /// Supports both ground-referenced (`SKEL_ROOT` at ground `z = 0`, feet at `z >= 0`) and
    /// pelvis-centered (`SKEL_ROOT` at capsule center, feet at `z < -0.10`) rest poses.
    /// Missing or non-finite bones fall back cleanly to `SkeletonMetrics::preset_average()`.
    pub fn from_rest_pose_positions(
        rest_obj_positions: &[(u16, [f32; 3])],
        skel_scale: f32,
    ) -> Self {
        let avg = Self::preset_average();
        if rest_obj_positions.is_empty() {
            return avg;
        }
        let scale = if skel_scale.is_finite() && skel_scale > 1e-4 {
            skel_scale
        } else {
            1.0
        };

        let pos = |bone_id: u16| -> Option<Vec3> {
            rest_obj_positions.iter().find_map(|&(id, p)| {
                if id == bone_id {
                    let v = Vec3::from_array(p);
                    v.is_finite().then_some(v * scale)
                } else {
                    None
                }
            })
        };

        let to_mm = |meters: f32| -> u16 {
            if meters.is_finite() {
                (meters * 1000.0).round().clamp(0.0, u16::MAX as f32) as u16
            } else {
                0
            }
        };

        let l_ua = pos(crate::bones::SKEL_L_UPPER_ARM);
        let l_fa = pos(crate::bones::SKEL_L_FOREARM);
        let l_hand = pos(crate::bones::SKEL_L_HAND);
        let r_ua = pos(crate::bones::SKEL_R_UPPER_ARM);
        let r_fa = pos(crate::bones::SKEL_R_FOREARM);
        let r_hand = pos(crate::bones::SKEL_R_HAND);

        let left_arm_len = match (l_ua, l_fa, l_hand) {
            (Some(ua), Some(fa), Some(h)) => Some(ua.distance(fa) + fa.distance(h)),
            _ => None,
        };
        let right_arm_len = match (r_ua, r_fa, r_hand) {
            (Some(ua), Some(fa), Some(h)) => Some(ua.distance(fa) + fa.distance(h)),
            _ => None,
        };
        let shoulder_width_m = match (l_ua, r_ua) {
            (Some(l), Some(r)) => {
                let d = l.distance(r);
                (d.is_finite() && d > 1e-4).then_some(d)
            }
            _ => None,
        };
        let arm_span_mm = match (shoulder_width_m, left_arm_len, right_arm_len) {
            (Some(sw), Some(la), Some(ra)) => to_mm((sw + la + ra) / 0.95).max(1),
            (Some(sw), Some(arm), None) | (Some(sw), None, Some(arm)) => {
                to_mm((sw + 2.0 * arm) / 0.95).max(1)
            }
            _ => avg.arm_span_mm,
        };

        let l_thigh = pos(crate::bones::SKEL_L_THIGH);
        let l_calf = pos(crate::bones::SKEL_L_CALF);
        let l_foot = pos(crate::bones::SKEL_L_FOOT);
        let r_thigh = pos(crate::bones::SKEL_R_THIGH);
        let r_calf = pos(crate::bones::SKEL_R_CALF);
        let r_foot = pos(crate::bones::SKEL_R_FOOT);

        let mut upper_leg_sum = 0.0f32;
        let mut upper_leg_cnt = 0u32;
        if let (Some(t), Some(c)) = (l_thigh, l_calf) {
            upper_leg_sum += t.distance(c);
            upper_leg_cnt += 1;
        }
        if let (Some(t), Some(c)) = (r_thigh, r_calf) {
            upper_leg_sum += t.distance(c);
            upper_leg_cnt += 1;
        }
        let upper_leg_measured = (upper_leg_cnt > 0)
            .then(|| to_mm(upper_leg_sum / upper_leg_cnt as f32))
            .filter(|&v| v > 0);
        let upper_leg_mm = upper_leg_measured.unwrap_or(avg.upper_leg_mm);

        let mut lower_leg_sum = 0.0f32;
        let mut lower_leg_cnt = 0u32;
        if let (Some(c), Some(f)) = (l_calf, l_foot) {
            lower_leg_sum += c.distance(f);
            lower_leg_cnt += 1;
        }
        if let (Some(c), Some(f)) = (r_calf, r_foot) {
            lower_leg_sum += c.distance(f);
            lower_leg_cnt += 1;
        }
        let lower_leg_measured = (lower_leg_cnt > 0)
            .then(|| to_mm(lower_leg_sum / lower_leg_cnt as f32))
            .filter(|&v| v > 0);
        let lower_leg_mm = lower_leg_measured.unwrap_or(avg.lower_leg_mm);

        let root_z = pos(crate::bones::SKEL_ROOT).map_or(0.0, |p| p.z);
        let mut foot_z_sum = 0.0f32;
        let mut foot_z_cnt = 0u32;
        if let Some(f) = l_foot {
            foot_z_sum += f.z - root_z;
            foot_z_cnt += 1;
        }
        if let Some(f) = r_foot {
            foot_z_sum += f.z - root_z;
            foot_z_cnt += 1;
        }
        let (heel_offset_mm, sole_z) = if foot_z_cnt > 0 {
            let mean_foot_z_rel = foot_z_sum / foot_z_cnt as f32;
            if mean_foot_z_rel < -0.10 {
                // Pelvis-centered rest pose (e.g. RAGE crSkeletonData with feet below SKEL_ROOT).
                let heel_m = (avg.heel_offset_mm as f32 / 1000.0) * scale;
                (to_mm(heel_m), root_z + mean_foot_z_rel - heel_m)
            } else {
                // Ground-referenced rest pose (SKEL_ROOT at sole plane z = 0).
                (to_mm(mean_foot_z_rel.max(0.0)), root_z)
            }
        } else {
            (avg.heel_offset_mm, root_z)
        };

        let pelvis_height_mm = pos(crate::bones::SKEL_PELVIS)
            .map(|p| to_mm((p.z - sole_z).max(0.0)))
            .filter(|&v| v > 0)
            .or_else(|| match (upper_leg_measured, lower_leg_measured) {
                (Some(u), Some(l)) => Some(heel_offset_mm.saturating_add(u).saturating_add(l)),
                _ => None,
            })
            .unwrap_or(avg.pelvis_height_mm);

        let mut shoulder_z_sum = 0.0f32;
        let mut shoulder_z_cnt = 0u32;
        for id in [
            crate::bones::SKEL_SPINE3,
            crate::bones::SKEL_L_UPPER_ARM,
            crate::bones::SKEL_R_UPPER_ARM,
        ] {
            if let Some(p) = pos(id) {
                shoulder_z_sum += p.z - sole_z;
                shoulder_z_cnt += 1;
            }
        }
        let shoulder_height_mm = if shoulder_z_cnt > 0 {
            let mm = to_mm((shoulder_z_sum / shoulder_z_cnt as f32).max(0.0));
            if mm > 0 {
                mm
            } else {
                avg.shoulder_height_mm
            }
        } else {
            avg.shoulder_height_mm
        };

        let mut metrics = Self::from_measurements_mm(
            pelvis_height_mm,
            shoulder_height_mm,
            arm_span_mm,
            upper_leg_mm,
            lower_leg_mm,
            heel_offset_mm,
        );
        if let Some(sw) = shoulder_width_m {
            let q_sw = quantize_mm_5(to_mm(sw));
            if q_sw > 0 {
                metrics.shoulder_width_mm = q_sw;
                metrics.recompute_hash();
            }
        }
        metrics
    }
}

/// Stable identity key for caching per-ped anatomical scans and body-volume profiles
/// across outfits and sessions without leaking transient props or animation pose state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct AnatomyIdentityKey {
    pub ped_model_hash: u64,
    pub base_body_upper_hash: u64,
    pub base_body_lower_hash: u64,
    pub skeleton_sig_hash: u64,
    pub weight_bucket_q: i8,
}

impl AnatomyIdentityKey {
    /// Deterministic 64-bit FNV-1a hash of all identity fields.
    pub const fn stable_hash(&self) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        let fields = [
            self.ped_model_hash,
            self.base_body_upper_hash,
            self.base_body_lower_hash,
            self.skeleton_sig_hash,
        ];
        let mut i = 0;
        while i < fields.len() {
            let bytes = fields[i].to_le_bytes();
            let mut j = 0;
            while j < 8 {
                h ^= bytes[j] as u64;
                h = h.wrapping_mul(0x00000100000001b3);
                j += 1;
            }
            i += 1;
        }
        h ^= (self.weight_bucket_q as u8) as u64;
        h = h.wrapping_mul(0x00000100000001b3);
        h
    }

    /// Filesystem-safe canonical slug for per-anatomy cache files.
    pub fn file_slug(&self) -> String {
        let sign = if self.weight_bucket_q < 0 { 'm' } else { 'p' };
        let mag = self.weight_bucket_q.unsigned_abs();
        format!(
            "ped_{:016x}_w{}{:03}_{:016x}",
            self.ped_model_hash,
            sign,
            mag,
            self.stable_hash()
        )
    }
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct ActorStateFlags: u32 {
        const IS_PLAYER      = 1 << 0;
        const IN_COMBAT      = 1 << 1;
        const RAGDOLL        = 1 << 2;
        const IN_VEHICLE     = 1 << 3;
        const DEAD           = 1 << 4;
        const DOWNED         = 1 << 5;
        const MASKED         = 1 << 6;
        const LETHAL_PENDING = 1 << 7;
        /// Snapshot `bones` were read directly from live engine world-space bone matrices
        /// (e.g., RAGE `crSkeleton::m_ObjectTransforms * m_ParentMatrix`) and are already in
        /// current world space — grounding must never re-anchor them against `SKEL_ROOT`.
        const BONES_LIVE_WORLD_SPACE = 1 << 8;
        /// Ped is currently executing a native RAGE world scenario (`IS_PED_USING_ANY_SCENARIO`).
        const USING_SCENARIO = 1 << 9;
        /// Entity is currently attached to a prop/seat/vehicle (`IS_ENTITY_ATTACHED`).
        const ATTACHED_TO_PROP = 1 << 10;
        /// The native fit is published for this actor's current skeleton. Costume changes
        /// can clear this flag while the runtime retains the user's selected fit.
        const BODY_FIT_ACTIVE = 1 << 11;
        /// Stage 2 observed all five requested scales on this fit and skeleton generation.
        /// This says nothing about visible mesh or material changes.
        const BODY_FIT_CONFIRMED = 1 << 14;
        /// Actor bone rotations use the canonical T-pose basis. World-space positions
        /// alone do not imply this basis (e.g. hanging-arm fallback FK).
        const BONES_CANONICAL_ROTATIONS = 1 << 12;
        /// Native capture substituted a reference skeleton for missing live
        /// transforms. These bones are usable for planning only.
        const BONES_REFERENCE_FALLBACK = 1 << 13;
    }
}

bitflags! {
    /// RAGE 9 wearable/accessory slots observed by police BOLO descriptions and conditional layers.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct WearableFlags: u32 {
        const HAT           = 1 << 0;
        const GLASSES       = 1 << 1;
        const MASK          = 1 << 2;
        const JACKET        = 1 << 3;
        const GLOVES        = 1 << 4;
        const BAG           = 1 << 5;
        const EXPOSED_TORSO = 1 << 6;
        const EXPOSED_LOWER = 1 << 7;
        const UNIFORM       = 1 << 8;
    }
}

impl WearableFlags {
    pub fn from_canonical_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "hat" => Some(Self::HAT),
            "glasses" => Some(Self::GLASSES),
            "mask" => Some(Self::MASK),
            "jacket" => Some(Self::JACKET),
            "gloves" => Some(Self::GLOVES),
            "bag" => Some(Self::BAG),
            "exposed_torso" => Some(Self::EXPOSED_TORSO),
            "exposed_lower" => Some(Self::EXPOSED_LOWER),
            "uniform" => Some(Self::UNIFORM),
            _ => None,
        }
    }
}

/// RAGE 9 police BOLO ("Be On the Lookout") visual description snapshot for the player.
/// Removing distinctive items (hat, glasses, jacket) or swapping outfits reduces recognition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PoliceBoloSnapshot {
    pub active: bool,
    pub described_wearables: WearableFlags,
    pub described_outfit_hash: u64,
    pub described_vehicle_hash: u64,
    pub recognition_confidence: f32,
}

impl PoliceBoloSnapshot {
    /// Compute updated police recognition confidence in `[0.10, 1.0]` (or `0.0` when inactive)
    /// given the actor's current `WearableFlags` and `outfit_hash`.
    pub fn compute_recognition_match(
        self,
        current_wearables: WearableFlags,
        current_outfit_hash: u64,
    ) -> f32 {
        if !self.active {
            return 0.0;
        }
        let mut score = 1.0f32;
        if self.described_outfit_hash != 0 && current_outfit_hash != self.described_outfit_hash {
            score -= 0.25;
        }
        for w in [
            WearableFlags::HAT,
            WearableFlags::GLASSES,
            WearableFlags::JACKET,
            WearableFlags::BAG,
            WearableFlags::UNIFORM,
        ] {
            if self.described_wearables.contains(w) && !current_wearables.contains(w) {
                score -= 0.22;
            } else if !self.described_wearables.contains(w) && current_wearables.contains(w) {
                score -= 0.10;
            }
        }
        if self.described_wearables.contains(WearableFlags::MASK)
            && !current_wearables.contains(WearableFlags::MASK)
        {
            score = (score - 0.55).min(0.25);
        } else if !self.described_wearables.contains(WearableFlags::MASK)
            && current_wearables.contains(WearableFlags::MASK)
        {
            score -= 0.30;
        }
        score.clamp(0.10, 1.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u32)]
pub enum LimbSlot {
    LeftHand = 0,
    RightHand = 1,
    LeftFoot = 2,
    RightFoot = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BonePoseOverride {
    pub bone_id: u16,
    pub local_translation: Option<[f32; 3]>,
    pub local_rotation: Option<[f32; 4]>,
    #[serde(default)]
    pub local_scale: Option<[f32; 3]>,
    pub weight: f32,
}

impl BonePoseOverride {
    pub const fn new(
        bone_id: u16,
        local_translation: Option<[f32; 3]>,
        local_rotation: Option<[f32; 4]>,
        weight: f32,
    ) -> Self {
        Self {
            bone_id,
            local_translation,
            local_rotation,
            local_scale: None,
            weight,
        }
    }

    pub const fn with_scale(mut self, scale: [f32; 3]) -> Self {
        self.local_scale = Some(scale);
        self
    }
}

/// Engine-agnostic wardrobe/garment mutation action (RAGE 8/9 wearable states,
/// body-expression squash, sub-mesh masking, component swap, or category removal).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GarmentActionKind {
    WearableState {
        state_hash: u32,
    },
    ExpressionSquash {
        expression_id: u32,
        value: f32,
    },
    SubMeshMask {
        hide_chunk_bits: u32,
    },
    ComponentSwap {
        item_hash: u32,
        drawable_id: i32,
        texture_id: i32,
        drop_as_prop: bool,
    },
    /// Removes a wardrobe category. A non-zero `category_hash` is an engine category hash used
    /// as given; `0` asks the backend to remove the categories it maps to the command's
    /// [`GarmentSlotId`], and fails without touching anything when it maps none.
    RemoveCategory {
        category_hash: u32,
        drop_as_prop: bool,
    },
}

/// The one definition of a wardrobe slot and of its numeric id.
///
/// The id is what travels in `SceneCommand::SetGarmentState::slot`,
/// `SceneCommand::ApplyGarmentAction::slot_id`, the studio IPC request, the C-ABI
/// `set_garment_state` call, the `on_garment_state_changed` payload and the numeric form of the
/// Lua `host.set_garment_state` / `host.get_garment_state` slot argument. The stage converts its
/// own slot enum to this type and every engine backend keys its wardrobe tables by it, so the two
/// sides cannot number the slots differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum GarmentSlotId {
    Hat = 0,
    Eyewear = 1,
    Mask = 2,
    Outerwear = 3,
    Top = 4,
    UnderTop = 5,
    Bottom = 6,
    UnderBottom = 7,
    Footwear = 8,
    Gloves = 9,
    Accessory = 10,
}

impl GarmentSlotId {
    /// Every slot, in numeric-id order.
    pub const ALL: [Self; 11] = [
        Self::Hat,
        Self::Eyewear,
        Self::Mask,
        Self::Outerwear,
        Self::Top,
        Self::UnderTop,
        Self::Bottom,
        Self::UnderBottom,
        Self::Footwear,
        Self::Gloves,
        Self::Accessory,
    ];

    /// Largest valid numeric id.
    pub const MAX_ID: u8 = Self::Accessory as u8;

    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Hat),
            1 => Some(Self::Eyewear),
            2 => Some(Self::Mask),
            3 => Some(Self::Outerwear),
            4 => Some(Self::Top),
            5 => Some(Self::UnderTop),
            6 => Some(Self::Bottom),
            7 => Some(Self::UnderBottom),
            8 => Some(Self::Footwear),
            9 => Some(Self::Gloves),
            10 => Some(Self::Accessory),
            _ => None,
        }
    }

    /// Snake-case name used in manifests and by the Lua API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hat => "hat",
            Self::Eyewear => "eyewear",
            Self::Mask => "mask",
            Self::Outerwear => "outerwear",
            Self::Top => "top",
            Self::UnderTop => "under_top",
            Self::Bottom => "bottom",
            Self::UnderBottom => "under_bottom",
            Self::Footwear => "footwear",
            Self::Gloves => "gloves",
            Self::Accessory => "accessory",
        }
    }

    /// Parses a slot name, ignoring ASCII case and surrounding whitespace. Does not allocate.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL
            .into_iter()
            .find(|slot| slot.as_str().eq_ignore_ascii_case(name))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfaceHit {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
    pub hit_entity: Option<EntityHandle>,
}

/// Geometric shape swept during a [`WorldProbeRequest`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum WorldProbeShape {
    #[default]
    Ray,
    SweptSphere {
        radius_m: f32,
    },
}

/// Bitmask of collision layers queried by [`WorldProbeRequest`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(transparent)]
pub struct WorldProbeMask(pub u32);

impl WorldProbeMask {
    pub const WORLD: Self = Self(1);
    pub const VEHICLES: Self = Self(2);
    pub const PEDS: Self = Self(4);
    pub const RAGDOLLS: Self = Self(8);
    pub const OBJECTS: Self = Self(16);
    pub const FOLIAGE: Self = Self(256);
    pub const GROUND_DEFAULT: Self = Self(1 | 2 | 16);

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }
}

impl Default for WorldProbeMask {
    fn default() -> Self {
        Self::GROUND_DEFAULT
    }
}

impl std::ops::BitOr for WorldProbeMask {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for WorldProbeMask {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl std::ops::BitAnd for WorldProbeMask {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

/// Broad entity classification returned by [`WorldProbeHit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeEntityKind {
    StaticWorld,
    Vehicle,
    Ped,
    Object,
    #[default]
    Unknown,
}

/// Single ray or swept-sphere spatial probe request for batched world queries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldProbeRequest {
    pub start: [f32; 3],
    pub end: [f32; 3],
    #[serde(default)]
    pub shape: WorldProbeShape,
    #[serde(default)]
    pub mask: WorldProbeMask,
    #[serde(default)]
    pub ignore: Vec<EntityHandle>,
}

/// Hit payload returned by [`crate::bridge::GameBridge::probe_world_batch`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WorldProbeHit {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
    pub hit_entity: Option<EntityHandle>,
    pub entity_kind: ProbeEntityKind,
    pub entity_transform: Option<TransformPod>,
    pub material_hash: u32,
}

/// Result of a synchronous pre-entry slope and bounding-volume clearance probe.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpatialClearance {
    pub clear: bool,
    pub ground_slope_deg: f32,
    pub obstruction_dist_m: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WitnessEvent {
    pub witness: EntityHandle,
    pub subject: EntityHandle,
    pub distance_m: f32,
    pub line_of_sight: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorSnapshot {
    pub handle: EntityHandle,
    pub actor_seed: u64,
    pub archetype_hash: u64,
    pub root: TransformPod,
    pub velocity: [f32; 3],
    pub ground_normal: [f32; 3],
    pub skeleton: SkeletonMetrics,
    pub bone_slice: (u32, u16),
    #[serde(default)]
    pub pre_ik_bone_slice: (u32, u16),
    #[serde(default)]
    pub calibrated_hands: [Option<CalibratedHandGeometry>; 2],
    pub flags: ActorStateFlags,
    #[serde(default)]
    pub wearables: WearableFlags,
    #[serde(default)]
    pub outfit_hash: u64,
    pub health_norm: f32,
    pub stamina_norm: f32,
    pub active_anchor_id: Option<u64>,
    #[serde(default)]
    pub vehicle_handle: Option<EntityHandle>,
    #[serde(default)]
    pub vehicle_seat: Option<i8>,
    #[serde(default)]
    pub interior_id: u32,
    #[serde(default)]
    pub active_weapon_hash: u32,
    #[serde(default)]
    pub anatomy_key: AnatomyIdentityKey,
}

impl ActorSnapshot {
    /// Return the calibrated rest geometry for the requested hand (`false` = Left, `true` = Right).
    pub fn calibrated_hand(&self, is_right: bool) -> Option<&CalibratedHandGeometry> {
        self.calibrated_hands[usize::from(is_right)].as_ref()
    }
}

/// First-class RAGE 9 vehicle snapshot with seat/occupant graph for moving-frame interactions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VehicleSnapshot {
    pub handle: EntityHandle,
    pub model_hash: u64,
    pub class_hash: InternedId,
    pub root: TransformPod,
    pub velocity: [f32; 3],
    pub bounds_half_extents: [f32; 3],
    pub seat_count: u8,
    pub occupants: Vec<(i8, EntityHandle)>,
    pub engine_running: bool,
    pub locked: bool,
    pub health_norm: f32,
    pub plate_hash: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnchorSnapshot {
    pub anchor_id: u64,
    pub anchor_type: InternedId,
    pub transform: TransformPod,
    pub bounds_half_extents: [f32; 3],
    pub host_entity: Option<EntityHandle>,
    /// Optional parent entity (e.g. moving vehicle, boat, elevator, furniture prop).
    #[serde(default)]
    pub parent_entity: Option<EntityHandle>,
    /// Optional bone hash on `parent_entity` when attached to a moving vehicle/prop bone.
    #[serde(default)]
    pub parent_bone_hash: u32,
    pub reserved_by: Option<SceneInstanceId>,
}

/// Live attached prop geometry measured directly from the engine's model bounds
/// (`GET_MODEL_DIMENSIONS` in RAGE) so corridor & facial drivers adapt automatically
/// to any spawned prop's real dimensions without hardcoded sizes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttachedPropSnapshot {
    pub actor: EntityHandle,
    pub prop_hash: InternedId,
    pub bone_id: u16,
    /// Measured bounding-box half-extents `[hx, hy, hz]` in meters in prop-local space.
    pub bounds_half_extents: [f32; 3],
    /// Derived effective cross-sectional radius in meters (average of the two minor half-extents).
    pub radius_m: f32,
    /// Derived length along the prop's principal axis in meters (`2 * max(hx, hy, hz)`).
    pub length_m: f32,
    /// Local-space AABB minimum from `GET_MODEL_DIMENSIONS` (zeros if unavailable).
    #[serde(default)]
    pub min_local: [f32; 3],
    /// Local-space AABB maximum from `GET_MODEL_DIMENSIONS` (zeros if unavailable).
    #[serde(default)]
    pub max_local: [f32; 3],
    /// Prop origin-to-centroid offset `0.5 * (min_local + max_local)` for pivot compensation.
    #[serde(default)]
    pub pivot_offset_local: [f32; 3],
}

impl AttachedPropSnapshot {
    /// Derive cross-sectional radius and principal-axis length directly from bounding-box half-extents.
    pub fn from_half_extents(
        actor: EntityHandle,
        prop_hash: InternedId,
        bone_id: u16,
        half_extents: [f32; 3],
    ) -> Self {
        let mut h = [
            if half_extents[0].is_finite() { half_extents[0].abs() } else { 0.0 },
            if half_extents[1].is_finite() { half_extents[1].abs() } else { 0.0 },
            if half_extents[2].is_finite() { half_extents[2].abs() } else { 0.0 },
        ];
        let mut sorted = h;
        sorted.sort_by(|a, b| a.total_cmp(b));
        let radius_m = 0.5 * (sorted[0] + sorted[1]);
        let length_m = 2.0 * sorted[2];
        h = [h[0], h[1], h[2]];
        Self {
            actor,
            prop_hash,
            bone_id,
            bounds_half_extents: h,
            radius_m,
            length_m,
            min_local: [-h[0], -h[1], -h[2]],
            max_local: [h[0], h[1], h[2]],
            pivot_offset_local: [0.0; 3],
        }
    }

    /// Derive full prop bounds + asymmetric pivot offset from `(min_local, max_local)`.
    pub fn from_min_max(
        actor: EntityHandle,
        prop_hash: InternedId,
        bone_id: u16,
        min_local: [f32; 3],
        max_local: [f32; 3],
    ) -> Self {
        let mut min_c = [0.0f32; 3];
        let mut max_c = [0.0f32; 3];
        for i in 0..3 {
            let a = if min_local[i].is_finite() { min_local[i] } else { 0.0 };
            let b = if max_local[i].is_finite() { max_local[i] } else { 0.0 };
            min_c[i] = a.min(b);
            max_c[i] = a.max(b);
        }
        let half_extents = [
            0.5 * (max_c[0] - min_c[0]),
            0.5 * (max_c[1] - min_c[1]),
            0.5 * (max_c[2] - min_c[2]),
        ];
        let pivot_offset_local = [
            0.5 * (min_c[0] + max_c[0]),
            0.5 * (min_c[1] + max_c[1]),
            0.5 * (min_c[2] + max_c[2]),
        ];
        let mut sorted = half_extents;
        sorted.sort_by(|a, b| a.total_cmp(b));
        let radius_m = 0.5 * (sorted[0] + sorted[1]);
        let length_m = 2.0 * sorted[2];
        Self {
            actor,
            prop_hash,
            bone_id,
            bounds_half_extents: half_extents,
            radius_m,
            length_m,
            min_local: min_c,
            max_local: max_c,
            pivot_offset_local,
        }
    }
}

/// Read-only live weather, precipitation/wetness, time-of-day, lighting, interior, and ground
/// material telemetry captured per tick (VS4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentTelemetrySnapshot {
    pub weather_hash: InternedId,
    pub precipitation_norm: f32,
    pub wetness_norm: f32,
    pub time_of_day_sec: u32,
    pub ambient_light_norm: f32,
    pub interior_id: u32,
    pub ground_material_hash: InternedId,
}

/// Pre-allocated per-tick world snapshot reused in-place with zero runtime heap allocations.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub tick: TickId,
    pub sim_time_sec: f64,
    pub delta_sec: f32,
    #[serde(default)]
    pub game_clock_sec: f64,
    pub player_handle: EntityHandle,
    pub lock_on_target: Option<EntityHandle>,
    pub wanted_level: u8,
    #[serde(default)]
    pub police_bolo: PoliceBoloSnapshot,
    pub time_of_day_sec: u32,
    pub weather_hash: InternedId,
    pub venue_tag: InternedId,
    #[serde(default)]
    pub interior_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listener_transform: Option<TransformPod>,
    /// Live vertical camera FOV in degrees (0.0 = unspecified, runtime uses default).
    #[serde(default)]
    pub camera_fov_deg: f32,
    /// Normalized look input `[lr, ud]` (mouse delta / gamepad right-stick) sampled while an
    /// unlocked scripted camera is active (`+lr` = right, `+ud` = down).
    #[serde(default)]
    pub camera_look_xy: [f32; 2],
    /// Normalized move input `[lr, ud]` (WASD / gamepad left-stick) sampled while an unlocked
    /// scripted camera is active (`+lr` = right, `+ud` = back/down).
    #[serde(default)]
    pub camera_move_xy: [f32; 2],
    pub beat_bpm: f32,
    pub beat_phase: f32,
    pub actors: Vec<ActorSnapshot>,
    #[serde(default)]
    pub vehicles: Vec<VehicleSnapshot>,
    pub bones: Vec<(u16, TransformPod)>,
    #[serde(default)]
    pub pre_ik_bones: Vec<(u16, TransformPod)>,
    pub anchors: Vec<AnchorSnapshot>,
    pub witnesses: Vec<WitnessEvent>,
    /// Animation dictionaries confirmed loaded and resident on this tick (prevents T-posing).
    #[serde(default)]
    pub loaded_anim_dicts: Vec<AnimDictHash>,
    /// Live props currently attached to actors with measured model bounds.
    #[serde(default)]
    pub attached_props: Vec<AttachedPropSnapshot>,
    /// Engine-agnostic live world perception (per-contact terrain, obstacles, affordances, dimensions).
    #[serde(default)]
    pub world_perception: WorldPerceptionSnapshot,
    /// Read-only environment, weather, wetness, and lighting telemetry snapshot (VS4).
    #[serde(default)]
    pub environment: EnvironmentTelemetrySnapshot,
    /// Player / world Honor & reputation score (typically `-320..=320`).
    #[serde(default)]
    pub world_reputation: i32,
    /// Player cash balance in cents (`$1.00 = 100`).
    #[serde(default)]
    pub player_cash_cents: i32,
}

impl WorldSnapshot {
    pub fn with_capacity(actors: usize, bones: usize, anchors: usize, witnesses: usize) -> Self {
        Self {
            actors: Vec::with_capacity(actors),
            vehicles: Vec::with_capacity(16),
            bones: Vec::with_capacity(bones),
            pre_ik_bones: Vec::with_capacity(bones),
            anchors: Vec::with_capacity(anchors),
            witnesses: Vec::with_capacity(witnesses),
            loaded_anim_dicts: Vec::with_capacity(16),
            attached_props: Vec::with_capacity(8),
            world_perception: WorldPerceptionSnapshot::with_capacity(actors, 16, 8),
            ..Self::default()
        }
    }

    /// Clears all collections while preserving their heap allocations for the next tick.
    pub fn clear_in_place(&mut self) {
        self.tick = 0;
        self.sim_time_sec = 0.0;
        self.delta_sec = 0.0;
        self.game_clock_sec = 0.0;
        self.player_handle = EntityHandle::INVALID;
        self.lock_on_target = None;
        self.wanted_level = 0;
        self.police_bolo = PoliceBoloSnapshot::default();
        self.time_of_day_sec = 0;
        self.weather_hash = 0;
        self.venue_tag = 0;
        self.interior_id = 0;
        self.listener_transform = None;
        self.camera_fov_deg = 0.0;
        self.camera_look_xy = [0.0, 0.0];
        self.camera_move_xy = [0.0, 0.0];
        self.beat_bpm = 0.0;
        self.beat_phase = 0.0;
        self.actors.clear();
        self.vehicles.clear();
        self.bones.clear();
        self.pre_ik_bones.clear();
        self.anchors.clear();
        self.witnesses.clear();
        self.loaded_anim_dicts.clear();
        self.attached_props.clear();
        self.world_perception.clear_in_place();
        self.environment = EnvironmentTelemetrySnapshot::default();
        self.world_reputation = 0;
        self.player_cash_cents = 0;
    }

    /// Returns the most recently attached prop snapshot on `actor` matching `bone_id` (if any).
    pub fn attached_prop_for(
        &self,
        actor: EntityHandle,
        bone_id: u16,
    ) -> Option<&AttachedPropSnapshot> {
        self.attached_props
            .iter()
            .rev()
            .find(|p| p.actor == actor && p.bone_id == bone_id)
    }

    /// Returns the bone transform slice belonging to `actor`.
    pub fn bones_for(&self, actor: &ActorSnapshot) -> &[(u16, TransformPod)] {
        let start = actor.bone_slice.0 as usize;
        let end = start.saturating_add(actor.bone_slice.1 as usize);
        if end <= self.bones.len() {
            &self.bones[start..end]
        } else {
            &[]
        }
    }

    /// Returns the pre-IK bone transform slice belonging to `actor`, falling back to `bones_for(actor)`.
    pub fn pre_ik_bones_for(&self, actor: &ActorSnapshot) -> &[(u16, TransformPod)] {
        let (start, len) = actor.pre_ik_bone_slice;
        if len > 0 {
            let start = start as usize;
            let end = start.saturating_add(len as usize);
            if end <= self.pre_ik_bones.len() {
                return &self.pre_ik_bones[start..end];
            }
        }
        self.bones_for(actor)
    }

    /// Deterministic hash of the snapshot contents for trace regression diffing.
    pub fn content_hash(&self) -> u64 {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        let mut h: u64 = 0xcbf29ce484222325;
        for b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x00000100000001b3);
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bones::default_biped_bones;

    fn scale_bones_around_root(
        root: TransformPod,
        bones: &[(u16, TransformPod)],
        scale: f32,
    ) -> Vec<(u16, TransformPod)> {
        let root_pos = root.position_vec3();
        bones
            .iter()
            .map(|&(id, tf)| {
                let scaled_pos = root_pos + (tf.position_vec3() - root_pos) * scale;
                (id, TransformPod::from_glam(scaled_pos, tf.rotation_quat()))
            })
            .collect()
    }

    #[test]
    fn from_live_world_bones_derives_085_and_115_scaled_metrics_with_distinct_hashes() {
        let root = TransformPod::from_glam(
            Vec3::new(12.5, -4.0, 1.25),
            Quat::from_rotation_z(0.85),
        );
        let avg = SkeletonMetrics::preset_average();
        let avg_bones = default_biped_bones(root, avg);

        let derived_avg = SkeletonMetrics::from_live_world_bones(root, &avg_bones);
        let bones_085 = scale_bones_around_root(root, &avg_bones, 0.85);
        let bones_115 = scale_bones_around_root(root, &avg_bones, 1.15);

        let derived_085 = SkeletonMetrics::from_live_world_bones(root, &bones_085);
        let derived_115 = SkeletonMetrics::from_live_world_bones(root, &bones_115);

        assert_eq!(derived_085.pelvis_height_mm % 5, 0);
        assert_eq!(derived_085.shoulder_height_mm % 5, 0);
        assert_eq!(derived_085.arm_span_mm % 5, 0);
        assert_eq!(derived_085.upper_leg_mm % 5, 0);
        assert_eq!(derived_085.lower_leg_mm % 5, 0);
        assert_eq!(derived_085.heel_offset_mm % 5, 0);

        assert_eq!(
            derived_085.pelvis_height_mm,
            quantize_mm_5((950.0_f32 * 0.85).round() as u16)
        );
        assert_eq!(
            derived_085.shoulder_height_mm,
            quantize_mm_5((1460.0_f32 * 0.85).round() as u16)
        );
        assert_eq!(
            derived_115.pelvis_height_mm,
            quantize_mm_5((950.0_f32 * 1.15).round() as u16)
        );
        assert_eq!(
            derived_115.shoulder_height_mm,
            quantize_mm_5((1460.0_f32 * 1.15).round() as u16)
        );

        assert!(derived_085.arm_span_mm < derived_avg.arm_span_mm);
        assert!(derived_avg.arm_span_mm < derived_115.arm_span_mm);
        assert!(derived_085.upper_leg_mm < derived_avg.upper_leg_mm);
        assert!(derived_avg.upper_leg_mm < derived_115.upper_leg_mm);
        assert!(derived_085.lower_leg_mm < derived_avg.lower_leg_mm);
        assert!(derived_avg.lower_leg_mm < derived_115.lower_leg_mm);
        assert!(derived_085.chest_depth_mm < derived_avg.chest_depth_mm);
        assert!(derived_avg.chest_depth_mm < derived_115.chest_depth_mm);
        assert!(derived_085.chest_width_mm < derived_avg.chest_width_mm);
        assert!(derived_avg.chest_width_mm < derived_115.chest_width_mm);

        assert_ne!(derived_085.hash, derived_avg.hash);
        assert_ne!(derived_avg.hash, derived_115.hash);
        assert_ne!(derived_085.hash, derived_115.hash);
    }

    #[test]
    fn from_live_world_bones_falls_back_cleanly_for_missing_bones() {
        let avg = SkeletonMetrics::preset_average();
        let empty = SkeletonMetrics::from_live_world_bones(TransformPod::IDENTITY, &[]);
        assert_eq!(empty, avg);
    }

    #[test]
    fn entity_handle_is_valid_requires_non_zero_raw() {
        assert!(!EntityHandle::INVALID.is_valid());
        assert!(!EntityHandle::new(0, 0).is_valid());
        assert!(!EntityHandle::new(0, 1).is_valid());
        assert!(!EntityHandle::new(0, u32::MAX).is_valid());
        assert!(EntityHandle::new(1, 0).is_valid());
        assert!(EntityHandle::new(42, 7).is_valid());
    }

    #[test]
    fn world_snapshot_clear_in_place_resets_all_fields_including_interior_id() {
        let mut snap = WorldSnapshot::with_capacity(2, 8, 2, 2);
        snap.tick = 99;
        snap.sim_time_sec = 12.5;
        snap.delta_sec = 0.016;
        snap.game_clock_sec = 400.0;
        snap.player_handle = EntityHandle::new(1, 2);
        snap.lock_on_target = Some(EntityHandle::new(2, 1));
        snap.wanted_level = 3;
        snap.police_bolo.active = true;
        snap.time_of_day_sec = 43_200;
        snap.weather_hash = 0xCAFE;
        snap.venue_tag = 0xBEEF;
        snap.interior_id = 777;
        snap.listener_transform = Some(TransformPod::IDENTITY);
        snap.camera_fov_deg = 55.0;
        snap.beat_bpm = 124.0;
        snap.beat_phase = 0.75;
        snap.loaded_anim_dicts.push(0x1234);
        snap.player_cash_cents = 4250;

        snap.clear_in_place();
        assert_eq!(snap, WorldSnapshot::default());
        assert_eq!(snap.interior_id, 0);
        assert_eq!(snap.player_cash_cents, 0);
    }

    #[test]
    fn bone_pose_override_constructors_and_backward_compat_serde() {
        let base = BonePoseOverride::new(
            crate::bones::SKEL_HEAD,
            Some([0.0, 0.01, 0.02]),
            Some([0.0, 0.0, 0.0, 1.0]),
            0.75,
        );
        assert_eq!(base.local_scale, None);
        assert_eq!(base.bone_id, crate::bones::SKEL_HEAD);
        assert!((base.weight - 0.75).abs() < 1e-6);

        let scaled = base.with_scale([1.1, 0.9, 1.0]);
        assert_eq!(scaled.local_scale, Some([1.1, 0.9, 1.0]));

        // Legacy JSON missing `local_scale` must deserialize cleanly to `None`.
        let legacy_json = r#"{"bone_id":31086,"local_translation":null,"local_rotation":[0.0,0.0,0.0,1.0],"weight":1.0}"#;
        let parsed: BonePoseOverride = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(parsed.local_scale, None);
        assert_eq!(parsed.bone_id, 31086);
    }

    #[test]
    fn skeleton_metrics_directional_radii_hash_and_from_rest_pose_positions() {
        let avg = SkeletonMetrics::preset_average();
        assert_eq!(
            avg.shoulder_width_mm,
            quantize_mm_5((avg.shoulder_height_mm as f32 * 0.275) as u16)
        );
        assert_eq!(
            avg.chest_anterior_mm + avg.chest_posterior_mm,
            avg.chest_depth_mm
        );
        assert_eq!(
            avg.belly_anterior_mm + avg.belly_posterior_mm,
            avg.belly_depth_mm
        );
        assert_eq!(
            avg.pelvis_anterior_mm + avg.pelvis_posterior_mm,
            avg.pelvis_depth_mm
        );
        assert!(avg.chest_anterior_mm > avg.chest_posterior_mm);
        assert!(avg.belly_anterior_mm > avg.belly_posterior_mm);
        assert!(avg.pelvis_posterior_mm > avg.pelvis_anterior_mm);

        // Mutating directional radii changes hash upon recompute_hash().
        let mut tweaked = avg;
        tweaked.chest_anterior_mm += 15;
        tweaked.recompute_hash();
        assert_ne!(tweaked.hash, avg.hash);

        let mut tweaked_sw = avg;
        tweaked_sw.shoulder_width_mm += 20;
        tweaked_sw.recompute_hash();
        assert_ne!(tweaked_sw.hash, avg.hash);

        // Ground-referenced rest pose positions with skel_scale 1.0, 0.85, 1.15.
        let rest_ground: Vec<(u16, [f32; 3])> = default_biped_bones(TransformPod::IDENTITY, avg)
            .into_iter()
            .map(|(id, tf)| (id, tf.position))
            .collect();

        let m_100 = SkeletonMetrics::from_rest_pose_positions(&rest_ground, 1.0);
        let m_085 = SkeletonMetrics::from_rest_pose_positions(&rest_ground, 0.85);
        let m_115 = SkeletonMetrics::from_rest_pose_positions(&rest_ground, 1.15);

        assert_eq!(m_100.pelvis_height_mm, 950);
        assert_eq!(m_100.shoulder_height_mm, 1460);
        assert_eq!(m_100.heel_offset_mm, 25);
        assert!(m_100.shoulder_width_mm > 0 && m_100.shoulder_width_mm.is_multiple_of(5));
        assert!(m_085.pelvis_height_mm < m_100.pelvis_height_mm);
        assert!(m_100.pelvis_height_mm < m_115.pelvis_height_mm);
        assert!(m_085.shoulder_width_mm < m_100.shoulder_width_mm);
        assert!(m_100.shoulder_width_mm < m_115.shoulder_width_mm);
        assert_ne!(m_085.hash, m_100.hash);
        assert_ne!(m_100.hash, m_115.hash);

        // Pelvis-centered RAGE crSkeletonData rest pose (feet at z < -0.10 below root):
        // shifting all non-root bones by -0.95m in Z must produce matching heights & bone lengths!
        let rest_pelvis_centered: Vec<(u16, [f32; 3])> = rest_ground
            .iter()
            .map(|&(id, p)| {
                if id == crate::bones::SKEL_ROOT {
                    (id, [0.0, 0.0, 0.0])
                } else {
                    (id, [p[0], p[1], p[2] - 0.95])
                }
            })
            .collect();
        let m_rage = SkeletonMetrics::from_rest_pose_positions(&rest_pelvis_centered, 1.0);
        assert_eq!(m_rage.pelvis_height_mm, m_100.pelvis_height_mm);
        assert_eq!(m_rage.shoulder_height_mm, m_100.shoulder_height_mm);
        assert_eq!(m_rage.shoulder_width_mm, m_100.shoulder_width_mm);
        assert_eq!(m_rage.arm_span_mm, m_100.arm_span_mm);
        assert_eq!(m_rage.upper_leg_mm, m_100.upper_leg_mm);
        assert_eq!(m_rage.lower_leg_mm, m_100.lower_leg_mm);

        // Empty / non-finite scale fallback.
        assert_eq!(SkeletonMetrics::from_rest_pose_positions(&[], 1.0), avg);
        let m_nan = SkeletonMetrics::from_rest_pose_positions(&rest_ground, f32::NAN);
        assert_eq!(m_nan, m_100);
    }

    #[test]
    fn anatomy_identity_key_hash_slug_and_actor_snapshot_serde() {
        let key_a = AnatomyIdentityKey {
            ped_model_hash: 0x1122_3344_5566_7788,
            base_body_upper_hash: 0xAA,
            base_body_lower_hash: 0xBB,
            skeleton_sig_hash: 0xCC,
            weight_bucket_q: -12,
        };
        let key_b = AnatomyIdentityKey {
            weight_bucket_q: 12,
            ..key_a
        };
        assert_ne!(key_a.stable_hash(), key_b.stable_hash());
        assert_eq!(key_a.stable_hash(), key_a.stable_hash());

        let slug_a = key_a.file_slug();
        let slug_b = key_b.file_slug();
        assert_ne!(slug_a, slug_b);
        assert!(slug_a.contains("wm012"));
        assert!(slug_b.contains("wp012"));
        assert!(slug_a
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'));

        // Extreme i8::MIN must not overflow in file_slug().
        let key_min = AnatomyIdentityKey {
            weight_bucket_q: i8::MIN,
            ..key_a
        };
        assert!(key_min.file_slug().contains("wm128"));

        // ActorSnapshot roundtrips anatomy_key and defaults it when absent in legacy JSON.
        let snap = ActorSnapshot {
            handle: EntityHandle::new(1, 1),
            actor_seed: 42,
            archetype_hash: 0xBEEF,
            root: TransformPod::IDENTITY,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags: ActorStateFlags::empty(),
            wearables: WearableFlags::empty(),
            outfit_hash: 99,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: key_a,
        };
        let mut val = serde_json::to_value(&snap).unwrap();
        let roundtrip: ActorSnapshot = serde_json::from_value(val.clone()).unwrap();
        assert_eq!(roundtrip.anatomy_key, key_a);

        val.as_object_mut().unwrap().remove("anatomy_key");
        let legacy: ActorSnapshot = serde_json::from_value(val).unwrap();
        assert_eq!(legacy.anatomy_key, AnatomyIdentityKey::default());
    }

    #[test]
    fn garment_slot_id_numbering_and_names_are_stable() {
        // This numbering is public: Lua plugins, C plugins and the studio IPC all send it.
        let expected = [
            (0u8, "hat"),
            (1, "eyewear"),
            (2, "mask"),
            (3, "outerwear"),
            (4, "top"),
            (5, "under_top"),
            (6, "bottom"),
            (7, "under_bottom"),
            (8, "footwear"),
            (9, "gloves"),
            (10, "accessory"),
        ];
        assert_eq!(GarmentSlotId::ALL.len(), expected.len());
        for (slot, (id, name)) in GarmentSlotId::ALL.into_iter().zip(expected) {
            assert_eq!(slot.as_u8(), id);
            assert_eq!(slot.as_str(), name);
            assert_eq!(GarmentSlotId::from_u8(id), Some(slot));
            assert_eq!(GarmentSlotId::from_name(name), Some(slot));
            assert_eq!(
                serde_json::to_string(&slot).unwrap(),
                format!("\"{name}\"")
            );
        }
        assert_eq!(GarmentSlotId::MAX_ID, 10);
        assert_eq!(GarmentSlotId::from_u8(11), None);
        assert_eq!(GarmentSlotId::from_u8(u8::MAX), None);
        assert_eq!(GarmentSlotId::from_name("  Under_Top "), Some(GarmentSlotId::UnderTop));
        assert_eq!(GarmentSlotId::from_name("hats"), None);
        assert_eq!(GarmentSlotId::from_name(""), None);
    }

    #[test]
    fn garment_action_kind_and_world_probe_contracts_serde_and_masks() {
        let actions = [
            GarmentActionKind::WearableState {
                state_hash: 0x1234_5678,
            },
            GarmentActionKind::ExpressionSquash {
                expression_id: 7,
                value: 0.65,
            },
            GarmentActionKind::SubMeshMask {
                hide_chunk_bits: 0b1010,
            },
            GarmentActionKind::ComponentSwap {
                item_hash: 0xCAFE,
                drawable_id: 4,
                texture_id: 2,
                drop_as_prop: true,
            },
            GarmentActionKind::RemoveCategory {
                category_hash: 0xBEEF,
                drop_as_prop: false,
            },
        ];
        for action in actions {
            let json = serde_json::to_string(&action).unwrap();
            let decoded: GarmentActionKind = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, action);
        }

        assert_eq!(WorldProbeMask::WORLD.bits(), 1);
        assert_eq!(WorldProbeMask::VEHICLES.bits(), 2);
        assert_eq!(WorldProbeMask::PEDS.bits(), 4);
        assert_eq!(WorldProbeMask::RAGDOLLS.bits(), 8);
        assert_eq!(WorldProbeMask::OBJECTS.bits(), 16);
        assert_eq!(WorldProbeMask::FOLIAGE.bits(), 256);
        assert_eq!(
            WorldProbeMask::GROUND_DEFAULT,
            WorldProbeMask::WORLD | WorldProbeMask::VEHICLES | WorldProbeMask::OBJECTS
        );
        assert!(WorldProbeMask::GROUND_DEFAULT.contains(WorldProbeMask::VEHICLES));
        assert!(!WorldProbeMask::GROUND_DEFAULT.intersects(WorldProbeMask::PEDS));

        let req = WorldProbeRequest {
            start: [0.0, 0.0, 1.5],
            end: [0.0, 0.0, -0.5],
            shape: WorldProbeShape::SweptSphere { radius_m: 0.08 },
            mask: WorldProbeMask::GROUND_DEFAULT,
            ignore: vec![EntityHandle::new(1, 1)],
        };
        let req_rt: WorldProbeRequest =
            serde_json::from_str(&serde_json::to_string(&req).unwrap()).unwrap();
        assert_eq!(req_rt, req);

        let hit = WorldProbeHit {
            position: [0.0, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            distance: 1.42,
            hit_entity: Some(EntityHandle::new(5, 1)),
            entity_kind: ProbeEntityKind::Vehicle,
            entity_transform: Some(TransformPod::IDENTITY),
            material_hash: 0x9988,
        };
        let hit_rt: WorldProbeHit =
            serde_json::from_str(&serde_json::to_string(&hit).unwrap()).unwrap();
        assert_eq!(hit_rt, hit);
    }

    #[test]
    fn pre_ik_bones_calibrated_hand_and_closed_loop_clip_helpers() {
        let mut snap = WorldSnapshot::with_capacity(2, 8, 2, 2);
        assert!(snap.pre_ik_bones.capacity() >= 8);

        let left_hand = crate::calibration::CalibratedHandGeometry {
            digits: std::array::from_fn(|_| crate::calibration::CalibratedDigitRest {
                base_pos_l: [0.04, 0.0, 0.0],
                seg_vecs_l: [[0.02, 0.0, 0.0]; 4],
                rest_splay_deg: 0.0,
            }),
            ph_socket_local_m: Some([0.05, 0.0, -0.02]),
            ph_socket_rot_in_hand: None,
        };
        let post_tf = TransformPod::from_glam(Vec3::new(1.0, 2.0, 3.0), Quat::IDENTITY);
        let pre_tf = TransformPod::from_glam(Vec3::new(1.0, 2.0, 2.5), Quat::IDENTITY);
        snap.bones.push((crate::bones::SKEL_L_HAND, post_tf));
        snap.pre_ik_bones.push((crate::bones::SKEL_L_HAND, pre_tf));

        let actor = ActorSnapshot {
            handle: EntityHandle::new(1, 1),
            actor_seed: 1,
            archetype_hash: 1,
            root: TransformPod::IDENTITY,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 1),
            pre_ik_bone_slice: (0, 1),
            calibrated_hands: [Some(left_hand.clone()), None],
            flags: ActorStateFlags::empty(),
            wearables: WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: AnatomyIdentityKey::default(),
        };
        assert_eq!(actor.calibrated_hand(false), Some(&left_hand));
        assert_eq!(actor.calibrated_hand(true), None);
        assert_eq!(snap.pre_ik_bones_for(&actor), &[(crate::bones::SKEL_L_HAND, pre_tf)]);

        let fallback_actor = ActorSnapshot {
            pre_ik_bone_slice: (0, 0),
            ..actor
        };
        assert_eq!(
            snap.pre_ik_bones_for(&fallback_actor),
            &[(crate::bones::SKEL_L_HAND, post_tf)]
        );

        snap.clear_in_place();
        assert!(snap.pre_ik_bones.is_empty());

        for key in [
            "__backlot_wb_ik_assist:clip",
            "__backlot_corridor_head_aim:clip",
            "__backlot_corridor_pelvis_aim:clip",
            "__backlot_corridor_torso_aim:clip",
            "__backlot_corridor_contact_synth:clip",
            "__backlot_corridor_chain:clip",
            "__backlot_reactive_drivers:clip",
            "__backlot_contact_drivers:clip",
            "__backlot_spring_bones:clip",
            "__backlot_contact_synth:clip",
            "__backlot_subtle_contact:clip",
            "__backlot_spatial_graph:clip",
            "__backlot_spatial_graph_fingers:clip",
        ] {
            assert!(
                is_closed_loop_procedural_clip_hash(hash_canonical_str(key)),
                "{key} must match is_closed_loop_procedural_clip_hash"
            );
        }
        assert!(!is_closed_loop_procedural_clip_hash(hash_canonical_str(
            "clips/authored_idle.bclip"
        )));
    }
}
