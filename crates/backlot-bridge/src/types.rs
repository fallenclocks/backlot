use bitflags::bitflags;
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
        self.raw != 0 || self.gen != 0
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
    /// Front-to-back abdomen depth at `SKEL_Spine0`/`SKEL_Spine1` (5 mm quantized).
    #[serde(default)]
    pub belly_depth_mm: u16,
    /// Side-to-side waist breadth (5 mm quantized).
    #[serde(default)]
    pub waist_width_mm: u16,
    /// Front-to-back pelvis/glute depth at `SKEL_Pelvis` (5 mm quantized).
    #[serde(default)]
    pub pelvis_depth_mm: u16,
    /// Side-to-side hip breadth (5 mm quantized).
    #[serde(default)]
    pub hip_width_mm: u16,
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
        let q_chest_depth = quantize_mm_5((sh * 0.145) as u16);
        let q_chest_width = quantize_mm_5((sh * 0.245) as u16);
        let q_belly_depth = quantize_mm_5((sh * 0.140) as u16);
        let q_waist_width = quantize_mm_5((sh * 0.215) as u16);
        let q_pelvis_depth = quantize_mm_5((sh * 0.145) as u16);
        let q_hip_width = quantize_mm_5((sh * 0.235) as u16);
        let q_arm_radius = quantize_mm_5((sh * 0.030) as u16);
        let q_thigh_radius = quantize_mm_5((sh * 0.054) as u16);
        let q_limb_radius = quantize_mm_5(((q_arm_radius as u32 + q_thigh_radius as u32) / 2) as u16);
        let q_torso = q_chest_depth.max(q_belly_depth);

        let mut metrics = Self {
            pelvis_height_mm: q_pelvis,
            shoulder_height_mm: q_shoulder,
            arm_span_mm: q_arm,
            upper_leg_mm: q_upper_leg,
            lower_leg_mm: q_lower_leg,
            heel_offset_mm: q_heel,
            torso_depth_mm: q_torso,
            chest_depth_mm: q_chest_depth,
            chest_width_mm: q_chest_width,
            belly_depth_mm: q_belly_depth,
            waist_width_mm: q_waist_width,
            pelvis_depth_mm: q_pelvis_depth,
            hip_width_mm: q_hip_width,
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
        } else {
            self.chest_depth_mm = q;
            self.belly_depth_mm = q;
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
        self.belly_depth_mm = quantize_mm_5(belly_depth_mm);
        self.waist_width_mm = quantize_mm_5(waist_width_mm);
        self.pelvis_depth_mm = quantize_mm_5(pelvis_depth_mm);
        self.hip_width_mm = quantize_mm_5(hip_width_mm);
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

    /// Override footwear heel height (5 mm quantized) and recompute the cache hash.
    pub fn with_heel_offset_mm(mut self, heel_offset_mm: u16) -> Self {
        self.heel_offset_mm = quantize_mm_5(heel_offset_mm);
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

    fn recompute_hash(&mut self) {
        self.hash = Self::compute_hash([
            self.pelvis_height_mm,
            self.shoulder_height_mm,
            self.arm_span_mm,
            self.upper_leg_mm,
            self.lower_leg_mm,
            self.heel_offset_mm,
            self.torso_depth_mm,
            self.chest_depth_mm,
            self.chest_width_mm,
            self.belly_depth_mm,
            self.waist_width_mm,
            self.pelvis_depth_mm,
            self.hip_width_mm,
            self.limb_radius_mm,
            self.arm_radius_mm,
            self.thigh_radius_mm,
        ]);
    }

    const fn compute_hash(values: [u16; 16]) -> SkeletonHash {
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
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct ActorStateFlags: u32 {
        const IS_PLAYER       = 1 << 0;
        const IN_COMBAT       = 1 << 1;
        const RAGDOLL         = 1 << 2;
        const IN_VEHICLE      = 1 << 3;
        const DEAD            = 1 << 4;
        const DOWNED          = 1 << 5;
        const MASKED          = 1 << 6;
        const LETHAL_PENDING  = 1 << 7;
        // Sprint A extended posture/activity & identity flags (thin RAGE 9 read bridge)
        const SWIMMING        = 1 << 8;
        const CROUCHING       = 1 << 9;
        const SPRINTING       = 1 << 10;
        const FALLING         = 1 << 11;
        const WEAPON_DRAWN    = 1 << 12;
        const SEATED          = 1 << 13;
        const TRESPASSING     = 1 << 14;
        const ARRESTED        = 1 << 15;
        const LAW_ENFORCEMENT = 1 << 16;
        const COMPANION       = 1 << 17;
        const FEMALE_BODY     = 1 << 18;
        const NON_HUMAN       = 1 << 19;
        const CUTSCENE        = 1 << 20;
    }
}

impl ActorStateFlags {
    /// Coarse posture label derived from extended RAGE posture/activity flags.
    pub const fn posture_label(self) -> &'static str {
        if self.contains(Self::SWIMMING) {
            "swimming"
        } else if self.contains(Self::FALLING) {
            "falling"
        } else if self.contains(Self::RAGDOLL) {
            "ragdoll"
        } else if self.contains(Self::IN_VEHICLE) || self.contains(Self::SEATED) {
            "seated"
        } else if self.contains(Self::DOWNED) {
            "prone"
        } else if self.contains(Self::CROUCHING) {
            "crouching"
        } else if self.contains(Self::SPRINTING) {
            "sprinting"
        } else {
            "standing"
        }
    }
}

/// Read-only actor identity & demographic summary derived from `ActorSnapshot` + `ActorProfile`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorIdentitySnapshot {
    pub actor_handle: EntityHandle,
    pub display_name: String,
    pub model_hash: u64,
    pub body_type: &'static str,
    pub species: &'static str,
    pub rig_profile: &'static str,
    pub posture: &'static str,
    pub is_law_enforcement: bool,
    pub is_companion: bool,
    pub heading_yaw_rad: f32,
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
    /// Sanitize a per-bone local scale vector, clamping each finite axis into `[0.25, 4.0]`
    /// and replacing non-finite values with `1.0`.
    pub fn sanitize_scale(scale: [f32; 3]) -> [f32; 3] {
        [
            if scale[0].is_finite() {
                scale[0].clamp(0.25, 4.0)
            } else {
                1.0
            },
            if scale[1].is_finite() {
                scale[1].clamp(0.25, 4.0)
            } else {
                1.0
            },
            if scale[2].is_finite() {
                scale[2].clamp(0.25, 4.0)
            } else {
                1.0
            },
        ]
    }

    /// Builder helper to attach a sanitized `local_scale` to a bone pose override.
    pub fn with_scale(mut self, scale: [f32; 3]) -> Self {
        self.local_scale = Some(Self::sanitize_scale(scale));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfaceHit {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
    pub hit_entity: Option<EntityHandle>,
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
    #[serde(default)]
    pub player_cash_cents: i64,
    #[serde(default)]
    pub world_reputation: i32,
    pub weather_hash: InternedId,
    pub venue_tag: InternedId,
    pub beat_bpm: f32,
    pub beat_phase: f32,
    pub actors: Vec<ActorSnapshot>,
    #[serde(default)]
    pub vehicles: Vec<VehicleSnapshot>,
    pub bones: Vec<(u16, TransformPod)>,
    pub anchors: Vec<AnchorSnapshot>,
    pub witnesses: Vec<WitnessEvent>,
    /// Animation dictionaries confirmed loaded and resident on this tick (prevents T-posing).
    #[serde(default)]
    pub loaded_anim_dicts: Vec<AnimDictHash>,
}

impl WorldSnapshot {
    pub fn with_capacity(actors: usize, bones: usize, anchors: usize, witnesses: usize) -> Self {
        Self {
            actors: Vec::with_capacity(actors),
            vehicles: Vec::with_capacity(16),
            bones: Vec::with_capacity(bones),
            anchors: Vec::with_capacity(anchors),
            witnesses: Vec::with_capacity(witnesses),
            loaded_anim_dicts: Vec::with_capacity(16),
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
        self.player_cash_cents = 0;
        self.world_reputation = 0;
        self.weather_hash = 0;
        self.venue_tag = 0;
        self.beat_bpm = 0.0;
        self.beat_phase = 0.0;
        self.actors.clear();
        self.vehicles.clear();
        self.bones.clear();
        self.anchors.clear();
        self.witnesses.clear();
        self.loaded_anim_dicts.clear();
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
}
