//! Engine-agnostic `crSkeleton` & RAGE 8/9 hook contracts for pose propagation,
//! generic multi-layer pose stacks (`Override` / `Additive`), rest-pose delta retargeting,
//! physics/cloth bone preservation, cloth collider injection, and Euphoria handoff.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use backlot_bridge::{EntityHandle, SkeletonMetrics, TransformPod};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::triple_buffer::TripleBuffer;

/// Maximum per-bone translation delta (meters) allowed when applying procedural/bclip translations
/// directly to a live skeleton buffer, preventing malformed/unscaled exports from exploding meshes.
pub const MAX_SAFE_BONE_TRANSLATION_DELTA_M: f32 = 0.65;

/// Row-major 3x4 affine bone transform matrix (`48` bytes) used internally by Backlot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrBoneMatrix3x4 {
    pub rows: [[f32; 4]; 3],
}

/// RAGE 8/9 native `rage::TransformV` SIMD SQT skeleton buffer entry (`48` bytes, 16-byte aligned).
/// Verified from retail RDR2 (`rage::crSkeleton::Update`, `GetGlobalPosition`, `Attach`):
/// - `+0x00`: `rotation` (`QuatV`, `xyzw`)
/// - `+0x10`: `translation` (`Vec4V`, `xyz`)
/// - `+0x20`: `scale` (`Vec4V`, `xyz`)
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C, align(16))]
pub struct RageTransformV {
    pub rotation: [f32; 4],
    pub translation: [f32; 4],
    pub scale: [f32; 4],
}

const _: () = assert!(core::mem::size_of::<RageTransformV>() == 48);

impl Default for RageTransformV {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl RageTransformV {
    pub const IDENTITY: Self = Self {
        rotation: [0.0, 0.0, 0.0, 1.0],
        translation: [0.0, 0.0, 0.0, 0.0],
        scale: [1.0, 1.0, 1.0, 1.0],
    };

    #[inline]
    pub fn rotation_quat(&self) -> Quat {
        let q = Quat::from_xyzw(
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
            self.rotation[3],
        );
        if q.is_finite() && q.length_squared() > 1e-12 {
            q.normalize()
        } else {
            Quat::IDENTITY
        }
    }

    #[inline]
    pub fn translation_vec3(&self) -> Vec3 {
        Vec3::new(self.translation[0], self.translation[1], self.translation[2])
    }

    #[inline]
    pub fn scale_vec3(&self) -> Vec3 {
        Vec3::new(self.scale[0], self.scale[1], self.scale[2])
    }

    #[inline]
    pub fn is_finite_valid(&self) -> bool {
        self.rotation.iter().all(|v| v.is_finite())
            && self.translation[..3].iter().all(|v| v.is_finite())
            && self.scale[..3].iter().all(|v| v.is_finite())
            && self.rotation_quat().length_squared() > 1e-6
    }

    /// Compose `parent * local` matching RDR2 `crSkeleton::Update` SIMD SQT multiplication.
    #[inline]
    pub fn mul(&self, local: &Self) -> Self {
        let pq = self.rotation_quat();
        let lq = local.rotation_quat();
        let ps = self.scale_vec3();
        let ls = local.scale_vec3();
        let out_q = (pq * lq).normalize();
        let scaled_local_t = ps * local.translation_vec3();
        let out_t = self.translation_vec3() + pq.mul_vec3(scaled_local_t);
        let out_s = ps * ls;
        Self {
            rotation: [out_q.x, out_q.y, out_q.z, out_q.w],
            translation: [out_t.x, out_t.y, out_t.z, self.translation[3]],
            scale: [out_s.x, out_s.y, out_s.z, self.scale[3]],
        }
    }

    pub fn to_transform_pod(&self) -> TransformPod {
        TransformPod::from_glam(self.translation_vec3(), self.rotation_quat())
    }

    pub fn from_transform_pod(tf: TransformPod) -> Self {
        let q = tf.rotation_quat();
        Self {
            rotation: [q.x, q.y, q.z, q.w],
            translation: [tf.position[0], tf.position[1], tf.position[2], 0.0],
            scale: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

/// Native buffer representation inside `rage::crSkeleton`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkeletonTransformFormat {
    /// Contiguous `[Local[N], Object[N]]` buffer of 48-byte `RageTransformV` SQT entries
    /// (RDR2 RAGE 8 and expected GTA VI RAGE 9 layout).
    TransformV48,
    /// Separate `m_LocalMatrices` / `m_ObjectMatrices` buffers of 64-byte `RageMat34V` entries
    /// (GTA V RAGE 7 legacy layout).
    Mat34V64,
}

/// Data-driven struct layout specification for `CEntity` -> `crSkeleton` -> `crSkeletonData`.
/// Stored per `GameTargetProfile` (or loaded from `AddressLib`) so zero game-specific offsets
/// are hardcoded in the pose stack or retargeting logic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkeletonLayoutSpec {
    pub transform_format: SkeletonTransformFormat,
    /// Virtual table byte offset for `CEntity::GetFragInst()` (RDR2: `0xB8`).
    pub frag_inst_vtable_offset: usize,
    /// Offset from `fragInst*` to `fragCacheEntry*` (RDR2: `0x128`).
    pub frag_cache_offset: usize,
    /// Offset from `fragCacheEntry*` to `crSkeleton*` (RDR2: `0x160`).
    pub frag_cache_skeleton_offset: usize,
    /// Fallback offset from `CEntity*` to `fwDynamicEntityComponent*` (RDR2: `0xA8`).
    pub entity_dyn_comp_offset: usize,
    /// Fallback offset from `fwDynamicEntityComponent*` to `crSkeleton*` (RDR2: `0x40`).
    pub dyn_comp_skeleton_offset: usize,
    /// Offset from `crSkeleton*` to `m_Transforms` (`TransformV*`) (RDR2: `0x00`).
    pub skel_transforms_offset: usize,
    /// Offset from `crSkeleton*` to `m_ParentMatrix` (`Mat34V*`) (RDR2: `0x08`).
    pub skel_parent_matrix_offset: usize,
    /// Offset from `crSkeleton*` to `crSkeletonData* m_SkeletonDatas[...]` array (RDR2: `0x10`).
    pub skel_datas_array_offset: usize,
    /// Maximum composite sub-skeleton entries inline in `crSkeleton` (RDR2: `24`).
    pub skel_max_datas: usize,
    /// Offset from `crSkeleton*` to `u32 m_NumSkeletonDatas` (RDR2: `0xD0`).
    pub skel_num_datas_offset: usize,
    /// Offset from `crSkeleton*` to `u16 m_AttachBoneIndices[...]` (RDR2: `0xD8`).
    pub skel_attach_indices_offset: usize,
    /// Offset from `crSkeleton*` to `u32 m_TotalNumBones` (RDR2: `0x108`).
    pub skel_total_bones_offset: usize,
    /// Offset from `crSkeleton*` to `f32 m_Scale` (RDR2: `0x110`).
    pub skel_scale_offset: usize,
    /// Offset from `crSkeletonData*` to `crBoneData* m_Bones` (RDR2: `0x28`).
    pub skel_data_bones_offset: usize,
    /// Offset from `crSkeletonData*` to `i16* m_ParentIndices` (RDR2: `0x40`).
    pub skel_data_parent_indices_offset: usize,
    /// Offset from `crSkeletonData*` to `u16 m_NumBones` (RDR2: `0x5E`).
    pub skel_data_num_bones_offset: usize,
    /// Byte stride of each `crBoneData` entry (RDR2: `0x50` = 80 bytes).
    pub bone_data_stride: usize,
    /// Offset inside `crBoneData` to `QuatV m_DefaultRotation` (RDR2: `0x00`).
    pub bone_data_default_rot_offset: usize,
    /// Offset inside `crBoneData` to `Vec4V m_DefaultTranslation` (RDR2: `0x10`).
    pub bone_data_default_pos_offset: usize,
    /// Offset inside `crBoneData` to `Vec4V m_DefaultScale` (RDR2: `0x20`).
    pub bone_data_default_scale_offset: usize,
    /// Offset inside `crBoneData` to `u16 m_Id` bone tag (RDR2: `0x4A`).
    pub bone_data_id_offset: usize,
}

impl SkeletonLayoutSpec {
    /// Verified retail RDR2 (`RAGE 8`) `crSkeleton` & `crSkeletonData` layout.
    pub const fn rdr2_rage8() -> Self {
        Self {
            transform_format: SkeletonTransformFormat::TransformV48,
            frag_inst_vtable_offset: 0xB8,
            frag_cache_offset: 0x128,
            frag_cache_skeleton_offset: 0x160,
            entity_dyn_comp_offset: 0xA8,
            dyn_comp_skeleton_offset: 0x40,
            skel_transforms_offset: 0x00,
            skel_parent_matrix_offset: 0x08,
            skel_datas_array_offset: 0x10,
            skel_max_datas: 24,
            skel_num_datas_offset: 0xD0,
            skel_attach_indices_offset: 0xD8,
            skel_total_bones_offset: 0x108,
            skel_scale_offset: 0x110,
            skel_data_bones_offset: 0x28,
            skel_data_parent_indices_offset: 0x40,
            skel_data_num_bones_offset: 0x5E,
            bone_data_stride: 0x50,
            bone_data_default_rot_offset: 0x00,
            bone_data_default_pos_offset: 0x10,
            bone_data_default_scale_offset: 0x20,
            bone_data_id_offset: 0x4A,
        }
    }

    /// Initial GTA VI (`RAGE 9`) placeholder layout (zeroed offsets until Day-1 AddressLib
    /// verification populates it; hooks fail closed when offsets are unverified).
    pub const fn gta6_rage9_unverified() -> Self {
        Self {
            transform_format: SkeletonTransformFormat::TransformV48,
            frag_inst_vtable_offset: 0,
            frag_cache_offset: 0,
            frag_cache_skeleton_offset: 0,
            entity_dyn_comp_offset: 0,
            dyn_comp_skeleton_offset: 0,
            skel_transforms_offset: 0,
            skel_parent_matrix_offset: 0,
            skel_datas_array_offset: 0,
            skel_max_datas: 24,
            skel_num_datas_offset: 0,
            skel_attach_indices_offset: 0,
            skel_total_bones_offset: 0,
            skel_scale_offset: 0,
            skel_data_bones_offset: 0,
            skel_data_parent_indices_offset: 0,
            skel_data_num_bones_offset: 0,
            bone_data_stride: 0,
            bone_data_default_rot_offset: 0,
            bone_data_default_pos_offset: 0,
            bone_data_default_scale_offset: 0,
            bone_data_id_offset: 0,
        }
    }

    /// Returns `true` when this layout has non-zero verified offsets safe for live probing.
    pub const fn is_verified(&self) -> bool {
        self.skel_total_bones_offset != 0
            && self.bone_data_stride >= 0x4C
            && self.skel_data_num_bones_offset != 0
    }
}

/// Composition mode for a [`PoseLayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PoseLayerMode {
    /// Blend from the current animated bone pose toward the layer's target pose (`slerp`/`lerp`).
    Override,
    /// Compose the layer's delta rotation/translation on top of the current animated bone pose
    /// (ideal for breathing, recoil, look-at, lipsync, combat upper-body, physics jiggle).
    Additive,
}

/// Retargeting coordinate convention for a [`PoseLayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PoseRetargetMode {
    /// Backlot canonical `z_up_rh` (`-Y` forward) rest-pose delta (used by `.bclip` & Blender exports).
    /// Converted to RAGE character object space (`R_z(π)`) and conjugated by live `Q_rest_obj[parent]`.
    CanonicalDelta,
    /// Direct engine-native local bone SQT (for engine-space IK/physics/custom rigs).
    EngineLocalRaw,
}

/// Live rest-pose metadata for one bone discovered dynamically from `crSkeletonData`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveRestBone {
    pub bone_index: u16,
    pub engine_bone_id: u16,
    pub parent_index: i16,
    pub default_rot: [f32; 4],
    pub default_pos: [f32; 3],
    /// Cumulative rest-pose object-space orientation of THIS bone (`Q_rest_obj[i]`).
    pub rest_obj_rot: [f32; 4],
    /// Cumulative rest-pose object-space orientation of THIS bone's PARENT (`Q_rest_obj[parent]`).
    pub parent_rest_obj_rot: [f32; 4],
}

/// Pre-resolved single-bone pose write queued into the lock-free triple buffer so
/// worker-thread `crSkeleton::Update` performs zero allocations, zero locks, and zero pointer
/// chasing into `crSkeletonData`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedBoneWrite {
    pub bone_index: u16,
    pub engine_bone_id: u16,
    pub local_rotation: Option<[f32; 4]>,
    pub local_translation: Option<[f32; 3]>,
    pub local_scale: Option<[f32; 3]>,
    pub rest_local_rot: [f32; 4],
    pub rest_local_pos: [f32; 3],
    pub parent_rest_obj_rot: [f32; 4],
    pub weight: f32,
    pub apply_translation: bool,
}

/// Pre-resolved pose layer ready for zero-allocation application inside `crSkeleton::Update`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPoseLayer {
    pub layer_id: u64,
    pub priority: i16,
    pub mode: PoseLayerMode,
    pub retarget: PoseRetargetMode,
    pub pass: CrSkeletonPassOrder,
    pub weight: f32,
    pub writes: Vec<ResolvedBoneWrite>,
}

/// Convert a canonical Backlot `z_up_rh` (`-Y` forward) delta quaternion into RAGE character
/// object space (`+Y` forward, `+Z` up) via conjugation by `R_z(π)`.
#[inline]
pub fn canonical_quat_to_rage_obj_delta(q_canon: [f32; 4]) -> Option<Quat> {
    let q = Quat::from_xyzw(q_canon[0], q_canon[1], q_canon[2], q_canon[3]);
    if !q.is_finite() || q.length_squared() <= 1e-10 {
        return None;
    }
    let n = q.normalize();
    // Conjugation R_z(π) * q * R_z(π)^-1 negates X and Y components of the rotation axis.
    Some(Quat::from_xyzw(-n.x, -n.y, n.z, n.w))
}

/// Convert a canonical Backlot `z_up_rh` (`-Y` forward) displacement vector into RAGE character
/// object space (`+Y` forward, `+Z` up).
#[inline]
pub fn canonical_vec_to_rage_obj_delta(v_canon: [f32; 3]) -> Option<Vec3> {
    let v = Vec3::from_array(v_canon);
    if !v.is_finite() {
        return None;
    }
    Some(Vec3::new(-v.x, -v.y, v.z))
}

/// Compute the retargeted local bone quaternion for a single bone write.
///
/// Works identically for arbitrary bone axis conventions across RDR2 (RAGE 8), GTA VI (RAGE 9),
/// humanoid bipeds, quadrupeds, and custom `.yft` extra limbs:
/// - `CanonicalDelta` + `Override`:
///   `Q_target = Q_parent_rest_obj^-1 * Q_delta_obj * Q_parent_rest_obj * Q_rest_local`,
///   then `slerp(Q_anim_local, Q_target, w)`.
/// - `CanonicalDelta` + `Additive`:
///   `Q_local_delta = Q_parent_rest_obj^-1 * slerp(I, Q_delta_obj, w) * Q_parent_rest_obj`,
///   then `Q_local_delta * Q_anim_local`.
#[inline]
pub fn retarget_local_rotation(
    anim_local: Quat,
    rest_local: Quat,
    parent_rest_obj: Quat,
    raw_input_quat: [f32; 4],
    mode: PoseLayerMode,
    retarget: PoseRetargetMode,
    weight: f32,
) -> Option<Quat> {
    if !weight.is_finite() || weight <= 0.0 {
        return None;
    }
    let w = weight.clamp(0.0, 1.0);
    let anim = if anim_local.is_finite() && anim_local.length_squared() > 1e-10 {
        anim_local.normalize()
    } else {
        Quat::IDENTITY
    };

    match retarget {
        PoseRetargetMode::CanonicalDelta => {
            let mut delta_obj = canonical_quat_to_rage_obj_delta(raw_input_quat)?;
            if delta_obj.w < 0.0 {
                delta_obj = -delta_obj;
            }
            let p_obj = if parent_rest_obj.is_finite() && parent_rest_obj.length_squared() > 1e-10 {
                parent_rest_obj.normalize()
            } else {
                Quat::IDENTITY
            };
            let p_inv = p_obj.conjugate();
            match mode {
                PoseLayerMode::Override => {
                    let r_loc = if rest_local.is_finite() && rest_local.length_squared() > 1e-10 {
                        rest_local.normalize()
                    } else {
                        Quat::IDENTITY
                    };
                    let mut target = (p_inv * delta_obj * p_obj * r_loc).normalize();
                    if anim.dot(target) < 0.0 {
                        target = -target;
                    }
                    Some(anim.slerp(target, w).normalize())
                }
                PoseLayerMode::Additive => {
                    let scaled_obj = Quat::IDENTITY.slerp(delta_obj, w).normalize();
                    let local_delta = (p_inv * scaled_obj * p_obj).normalize();
                    Some((local_delta * anim).normalize())
                }
            }
        }
        PoseRetargetMode::EngineLocalRaw => {
            let q = Quat::from_xyzw(
                raw_input_quat[0],
                raw_input_quat[1],
                raw_input_quat[2],
                raw_input_quat[3],
            );
            if !q.is_finite() || q.length_squared() <= 1e-10 {
                return None;
            }
            let mut qn = q.normalize();
            match mode {
                PoseLayerMode::Override => {
                    if anim.dot(qn) < 0.0 {
                        qn = -qn;
                    }
                    Some(anim.slerp(qn, w).normalize())
                }
                PoseLayerMode::Additive => {
                    if qn.w < 0.0 {
                        qn = -qn;
                    }
                    let delta = Quat::IDENTITY.slerp(qn, w).normalize();
                    Some((anim * delta).normalize())
                }
            }
        }
    }
}

/// Compute a safely clamped retargeted local translation for a single bone write.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn retarget_local_translation(
    anim_local_pos: Vec3,
    rest_local_pos: Vec3,
    parent_rest_obj: Quat,
    raw_input_delta: [f32; 3],
    skel_scale: f32,
    mode: PoseLayerMode,
    retarget: PoseRetargetMode,
    weight: f32,
) -> Option<Vec3> {
    if !weight.is_finite() || weight <= 0.0 || !anim_local_pos.is_finite() {
        return None;
    }
    let w = weight.clamp(0.0, 1.0);
    let scale = if skel_scale.is_finite() && skel_scale > 0.1 && skel_scale < 10.0 {
        skel_scale
    } else {
        1.0
    };

    match retarget {
        PoseRetargetMode::CanonicalDelta => {
            let mut delta_obj = canonical_vec_to_rage_obj_delta(raw_input_delta)?;
            let len = delta_obj.length();
            if len > MAX_SAFE_BONE_TRANSLATION_DELTA_M {
                // Reject grossly unscaled/malformed translations (e.g. raw cm BVH > 5m) rather
                // than exploding the character mesh across the map.
                if len > 2.5 {
                    return None;
                }
                delta_obj *= MAX_SAFE_BONE_TRANSLATION_DELTA_M / len;
            }
            let p_obj = if parent_rest_obj.is_finite() && parent_rest_obj.length_squared() > 1e-10 {
                parent_rest_obj.normalize()
            } else {
                Quat::IDENTITY
            };
            let local_delta = p_obj.conjugate().mul_vec3(delta_obj) * scale;
            if !local_delta.is_finite() {
                return None;
            }
            match mode {
                PoseLayerMode::Override => {
                    let target = rest_local_pos + local_delta;
                    Some(anim_local_pos.lerp(target, w))
                }
                PoseLayerMode::Additive => Some(anim_local_pos + local_delta * w),
            }
        }
        PoseRetargetMode::EngineLocalRaw => {
            let v = Vec3::from_array(raw_input_delta);
            if !v.is_finite() {
                return None;
            }
            match mode {
                PoseLayerMode::Override => {
                    let delta = v - rest_local_pos;
                    if delta.length() > MAX_SAFE_BONE_TRANSLATION_DELTA_M {
                        return None;
                    }
                    Some(anim_local_pos.lerp(v, w))
                }
                PoseLayerMode::Additive => {
                    let clamped = if v.length() > MAX_SAFE_BONE_TRANSLATION_DELTA_M {
                        v.normalize_or_zero() * MAX_SAFE_BONE_TRANSLATION_DELTA_M
                    } else {
                        v
                    };
                    Some(anim_local_pos + clamped * w)
                }
            }
        }
    }
}

/// Apply an ordered slice of [`ResolvedPoseLayer`]s onto a live `RageTransformV` local-space
/// bone array (zero heap allocations, safe bounds & finiteness checks on every bone).
///
/// When `already_applied_additive_this_frame` is `true`, `PoseLayerMode::Additive` layers are
/// skipped so multi-pass `crSkeleton::Update` invocations within one game frame never double-apply
/// additive deltas.
pub fn apply_resolved_pose_layers_to_transform_v(
    layers: &[ResolvedPoseLayer],
    pass: CrSkeletonPassOrder,
    skel_scale: f32,
    already_applied_additive_this_frame: bool,
    local_transforms: &mut [RageTransformV],
) -> usize {
    let mut written = 0usize;
    for layer in layers {
        if layer.pass != pass {
            continue;
        }
        if already_applied_additive_this_frame && layer.mode == PoseLayerMode::Additive {
            continue;
        }
        let layer_w = if layer.weight.is_finite() {
            layer.weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if layer_w <= 0.0 || layer.writes.is_empty() {
            continue;
        }
        for w_entry in &layer.writes {
            let idx = w_entry.bone_index as usize;
            if idx >= local_transforms.len() {
                continue;
            }
            let effective_w = if w_entry.weight.is_finite() {
                (w_entry.weight * layer_w).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if effective_w <= 0.0 {
                continue;
            }

            let cur = &mut local_transforms[idx];
            let mut touched = false;
            let parent_obj = Quat::from_xyzw(
                w_entry.parent_rest_obj_rot[0],
                w_entry.parent_rest_obj_rot[1],
                w_entry.parent_rest_obj_rot[2],
                w_entry.parent_rest_obj_rot[3],
            );

            if let Some(rot_in) = w_entry.local_rotation {
                let rest_loc = Quat::from_xyzw(
                    w_entry.rest_local_rot[0],
                    w_entry.rest_local_rot[1],
                    w_entry.rest_local_rot[2],
                    w_entry.rest_local_rot[3],
                );
                if let Some(new_q) = retarget_local_rotation(
                    cur.rotation_quat(),
                    rest_loc,
                    parent_obj,
                    rot_in,
                    layer.mode,
                    layer.retarget,
                    effective_w,
                ) {
                    cur.rotation = [new_q.x, new_q.y, new_q.z, new_q.w];
                    touched = true;
                }
            }

            if w_entry.apply_translation {
                if let Some(pos_in) = w_entry.local_translation {
                    if let Some(new_p) = retarget_local_translation(
                        cur.translation_vec3(),
                        Vec3::from_array(w_entry.rest_local_pos),
                        parent_obj,
                        pos_in,
                        skel_scale,
                        layer.mode,
                        layer.retarget,
                        effective_w,
                    ) {
                        cur.translation[0] = new_p.x;
                        cur.translation[1] = new_p.y;
                        cur.translation[2] = new_p.z;
                        touched = true;
                    }
                }
            }

            if let Some(scale_in) = w_entry.local_scale {
                let sv = Vec3::from_array(scale_in);
                if sv.is_finite()
                    && sv.x > 0.1
                    && sv.x < 4.0
                    && sv.y > 0.1
                    && sv.y < 4.0
                    && sv.z > 0.1
                    && sv.z < 4.0
                {
                    let cur_s = cur.scale_vec3();
                    let next_s = match layer.mode {
                        PoseLayerMode::Override => cur_s.lerp(sv, effective_w),
                        PoseLayerMode::Additive => cur_s * Vec3::ONE.lerp(sv, effective_w),
                    };
                    cur.scale[0] = next_s.x;
                    cur.scale[1] = next_s.y;
                    cur.scale[2] = next_s.z;
                    touched = true;
                }
            }

            if touched {
                written += 1;
            }
        }
    }
    written
}

/// Compute cumulative rest-pose object orientations (`rest_obj_rot`, `parent_rest_obj_rot`)
/// across all composite sub-skeletons in a live skeleton snapshot.
pub fn compute_live_rest_object_rotations(
    bones: &mut [LiveRestBone],
    attach_bone_per_sub_skel: &[(usize, usize, Option<u16>)],
) {
    let n = bones.len();
    let mut resolved = vec![false; n];
    let mut obj_rots = vec![Quat::IDENTITY; n];

    // Map each composite bone index -> composite parent bone index (or None for root).
    let mut composite_parent = vec![-1i32; n];
    for &(base, count, attach_bone) in attach_bone_per_sub_skel {
        for local_i in 0..count {
            let idx = base + local_i;
            if idx >= n {
                break;
            }
            let p_local = bones[idx].parent_index;
            if p_local >= 0 {
                let p_comp = base + p_local as usize;
                if p_comp < n && p_comp != idx {
                    composite_parent[idx] = p_comp as i32;
                }
            } else if let Some(attach) = attach_bone {
                let p_comp = attach as usize;
                if p_comp < n && p_comp != idx {
                    composite_parent[idx] = p_comp as i32;
                }
            }
        }
    }

    fn resolve_idx(
        idx: usize,
        bones: &[LiveRestBone],
        composite_parent: &[i32],
        resolved: &mut [bool],
        visiting: &mut [bool],
        obj_rots: &mut [Quat],
    ) -> Quat {
        if resolved[idx] {
            return obj_rots[idx];
        }
        let local_q = Quat::from_xyzw(
            bones[idx].default_rot[0],
            bones[idx].default_rot[1],
            bones[idx].default_rot[2],
            bones[idx].default_rot[3],
        );
        let local_q = if local_q.is_finite() && local_q.length_squared() > 1e-10 {
            local_q.normalize()
        } else {
            Quat::IDENTITY
        };
        if visiting[idx] {
            obj_rots[idx] = local_q;
            resolved[idx] = true;
            return local_q;
        }
        visiting[idx] = true;
        let parent_q = if composite_parent[idx] >= 0 {
            resolve_idx(
                composite_parent[idx] as usize,
                bones,
                composite_parent,
                resolved,
                visiting,
                obj_rots,
            )
        } else {
            Quat::IDENTITY
        };
        let out = (parent_q * local_q).normalize();
        obj_rots[idx] = out;
        resolved[idx] = true;
        visiting[idx] = false;
        out
    }

    let mut visiting = vec![false; n];
    for i in 0..n {
        let obj = resolve_idx(
            i,
            bones,
            &composite_parent,
            &mut resolved,
            &mut visiting,
            &mut obj_rots,
        );
        let parent_obj = if composite_parent[i] >= 0 {
            obj_rots[composite_parent[i] as usize]
        } else {
            Quat::IDENTITY
        };
        bones[i].rest_obj_rot = [obj.x, obj.y, obj.z, obj.w];
        bones[i].parent_rest_obj_rot = [parent_obj.x, parent_obj.y, parent_obj.z, parent_obj.w];
    }
}

/// Pre-resolved bone indices for zero-allocation real-time arm-vs-torso/coat/gunbelt
/// self-collision pushout and foot-floor anti-sinking clamp inside `crFrame::FastPoseAndUpdate`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SelfCollisionArmIndices {
    pub enabled: bool,
    pub root_idx: u16,
    pub pelvis_idx: u16,
    pub chest_idx: u16,
    pub l_shoulder_parent_idx: i16,
    pub l_upper_arm_idx: u16,
    pub l_forearm_idx: u16,
    pub l_hand_idx: u16,
    pub r_shoulder_parent_idx: i16,
    pub r_upper_arm_idx: u16,
    pub r_forearm_idx: u16,
    pub r_hand_idx: u16,
    pub l_foot_idx: u16,
    pub r_foot_idx: u16,
    /// Object-space Z of planted feet in neutral standing rest pose (e.g. `-0.90m` on RDR2 peds).
    /// When `foot_floor_clamp_enabled` is true, if either foot drops below this Z, `root_idx` is
    /// shifted upward so feet never clip into the ground.
    pub foot_floor_z: f32,
    pub foot_floor_clamp_enabled: bool,
    /// Capsule radius around pelvis-to-chest axis (derived dynamically from actor shoulder width).
    pub torso_radius_m: f32,
    /// Forearm/hand capsule radius (derived dynamically from actor shoulder width).
    pub arm_radius_m: f32,
    /// Smooth blend weight (`0.0..=1.0`) matching the active pose layer so blend-in never snaps.
    pub blend_weight: f32,
}

/// Closest points `(p_on_a, p_on_b)` between finite 3D line segments `a0..a1` and `b0..b1`.
#[inline]
fn closest_points_segments(a0: Vec3, a1: Vec3, b0: Vec3, b1: Vec3) -> (Vec3, Vec3) {
    let d1 = a1 - a0;
    let d2 = b1 - b0;
    let r = a0 - b0;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    let f = d2.dot(r);

    let (s, t) = if a <= 1e-8 && e <= 1e-8 {
        (0.0, 0.0)
    } else if a <= 1e-8 {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(r);
        if e <= 1e-8 {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom.abs() > 1e-8 {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t)
        }
    };
    (a0 + d1 * s, b0 + d2 * t)
}

/// Push a single arm (`shoulder -> elbow -> hand`) cleanly outside the actor's torso/coat/gunbelt
/// capsule (`pelvis -> chest`) by applying a minimal swing rotation to `local_transforms[upper_idx]`.
#[allow(clippy::too_many_arguments)]
fn push_arm_outside_torso_capsule(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    pelvis_pos: Vec3,
    chest_pos: Vec3,
    shoulder_parent_idx: i16,
    upper_idx: usize,
    forearm_idx: usize,
    hand_idx: usize,
    min_dist: f32,
    outward_fallback_dir: Vec3,
    blend_weight: f32,
) -> bool {
    if upper_idx >= local_transforms.len()
        || upper_idx >= object_transforms.len()
        || forearm_idx >= object_transforms.len()
        || hand_idx >= object_transforms.len()
    {
        return false;
    }

    let sh_pos = object_transforms[upper_idx].translation_vec3();
    let el_orig = object_transforms[forearm_idx].translation_vec3();
    let hn_orig = object_transforms[hand_idx].translation_vec3();
    if !sh_pos.is_finite() || !el_orig.is_finite() || !hn_orig.is_finite() {
        return false;
    }

    // Up to 3 lightweight spherical-arc iterations (~60 ns) with a C1-smooth soft cushion
    // (`SOFT_MARGIN = 0.035m`) so arms glide cleanly around the torso with zero boundary jitter.
    const SOFT_MARGIN: f32 = 0.035;
    let trigger_dist = min_dist + SOFT_MARGIN;
    let mut total_delta_obj = Quat::IDENTITY;
    let mut any_push = false;
    let mut el_pos = el_orig;
    let mut hn_pos = hn_orig;

    for _ in 0..3 {
        // Test only the forearm-to-hand segment against the torso capsule: the upper arm attaches
        // directly to the shoulder socket (~0.18m from spine), so testing mid-upper-arm against a
        // >0.20m torso capsule causes false shoulder pushouts and jitter on clear hanging arms.
        let (p_torso, p_arm) = closest_points_segments(pelvis_pos, chest_pos, el_pos, hn_pos);
        let dist = (p_arm - p_torso).length();

        if dist >= trigger_dist {
            break;
        }

        // Compute horizontal-biased outward escape normal so arms swing cleanly around torso/belt
        // rather than popping upward into the armpit.
        let mut diff = p_arm - p_torso;
        diff.z *= 0.2;
        let escape_dir = if diff.length_squared() > 1e-6 {
            diff.normalize()
        } else {
            outward_fallback_dir.normalize_or_zero()
        };
        if escape_dir.length_squared() <= 1e-6 {
            break;
        }

        // C1-smooth pushout: zero at `min_dist + SOFT_MARGIN`, smoothly increasing to full
        // clearance below `min_dist` (eliminates the 1.5 cm step-discontinuity jitter!).
        let pen = if dist >= min_dist {
            let t = (trigger_dist - dist) / SOFT_MARGIN;
            0.5 * SOFT_MARGIN * t * t
        } else {
            (min_dist - dist) + 0.5 * SOFT_MARGIN
        };
        if pen <= 1e-4 {
            break;
        }
        let pushed_pt = p_arm + escape_dir * pen;
        let v_before = p_arm - sh_pos;
        let v_after = pushed_pt - sh_pos;
        if v_before.length_squared() <= 1e-5 || v_after.length_squared() <= 1e-5 {
            break;
        }

        let step_q = Quat::from_rotation_arc(v_before.normalize(), v_after.normalize());
        if !step_q.is_finite() {
            break;
        }
        total_delta_obj = (step_q * total_delta_obj).normalize();
        el_pos = sh_pos + total_delta_obj.mul_vec3(el_orig - sh_pos);
        hn_pos = sh_pos + total_delta_obj.mul_vec3(hn_orig - sh_pos);
        any_push = true;
    }

    if !any_push {
        return false;
    }

    // Cap total per-frame pushout to 75 degrees and smoothly scale by active pose blend weight.
    let (axis, angle) = total_delta_obj.to_axis_angle();
    let scaled_angle = angle.min(1.309) * blend_weight.clamp(0.0, 1.0);
    let clamped_obj = if scaled_angle.is_finite() && scaled_angle > 1e-4 {
        Quat::from_axis_angle(axis, scaled_angle)
    } else {
        return false;
    };

    let parent_obj = if shoulder_parent_idx >= 0 && (shoulder_parent_idx as usize) < object_transforms.len()
    {
        object_transforms[shoulder_parent_idx as usize].rotation_quat()
    } else {
        Quat::IDENTITY
    };
    let local_delta = (parent_obj.conjugate() * clamped_obj * parent_obj).normalize();
    let cur_local = local_transforms[upper_idx].rotation_quat();
    let next_local = (local_delta * cur_local).normalize();
    if !next_local.is_finite() {
        return false;
    }
    local_transforms[upper_idx].rotation = [next_local.x, next_local.y, next_local.z, next_local.w];
    true
}

/// Real-time arm-vs-torso/coat/gunbelt self-collision solver running directly on live
/// `RageTransformV` local/object buffers with zero allocations.
///
/// Returns the number of arms pushed outside the torso capsule (`0`, `1`, or `2`).
pub fn resolve_arm_torso_self_collision(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    spec: &SelfCollisionArmIndices,
) -> usize {
    if !spec.enabled {
        return 0;
    }
    let pel_idx = spec.pelvis_idx as usize;
    let ch_idx = spec.chest_idx as usize;
    if pel_idx >= object_transforms.len() || ch_idx >= object_transforms.len() {
        return 0;
    }
    let pelvis_pos = object_transforms[pel_idx].translation_vec3();
    let chest_pos = object_transforms[ch_idx].translation_vec3();
    if !pelvis_pos.is_finite() || !chest_pos.is_finite() {
        return 0;
    }
    // Extend capsule slightly below pelvis (-0.12m) to protect hip/gunbelt/holster volume.
    let torso_bot = pelvis_pos - Vec3::new(0.0, 0.0, 0.12);
    let min_dist = (spec.torso_radius_m + spec.arm_radius_m).clamp(0.14, 0.45);
    let blend_weight = if spec.blend_weight.is_finite() && spec.blend_weight > 0.0 {
        spec.blend_weight.clamp(0.0, 1.0)
    } else {
        1.0
    };

    let mut pushed = 0usize;
    if push_arm_outside_torso_capsule(
        local_transforms,
        object_transforms,
        torso_bot,
        chest_pos,
        spec.l_shoulder_parent_idx,
        spec.l_upper_arm_idx as usize,
        spec.l_forearm_idx as usize,
        spec.l_hand_idx as usize,
        min_dist,
        Vec3::new(-1.0, 0.25, 0.0),
        blend_weight,
    ) {
        pushed += 1;
    }
    if push_arm_outside_torso_capsule(
        local_transforms,
        object_transforms,
        torso_bot,
        chest_pos,
        spec.r_shoulder_parent_idx,
        spec.r_upper_arm_idx as usize,
        spec.r_forearm_idx as usize,
        spec.r_hand_idx as usize,
        min_dist,
        Vec3::new(1.0, 0.25, 0.0),
        blend_weight,
    ) {
        pushed += 1;
    }

    // Bidirectional foot-floor ground lock: keeps the lowest planted foot flush on the standing
    // ground plane (`foot_floor_z`, with a 4 mm deadband) so straight legs never sink into the
    // ground AND bent knees never float above it.
    if spec.foot_floor_clamp_enabled && spec.foot_floor_z.is_finite() {
        let lf_idx = spec.l_foot_idx as usize;
        let rf_idx = spec.r_foot_idx as usize;
        let root_idx = spec.root_idx as usize;
        if lf_idx < object_transforms.len()
            && rf_idx < object_transforms.len()
            && root_idx < local_transforms.len()
        {
            let lf_z = object_transforms[lf_idx].translation[2];
            let rf_z = object_transforms[rf_idx].translation[2];
            if lf_z.is_finite() && rf_z.is_finite() {
                let min_foot_z = lf_z.min(rf_z);
                let foot_err = spec.foot_floor_z - min_foot_z;
                if foot_err.abs() > 0.004 {
                    let delta_z = foot_err.clamp(-0.18, 0.35) * blend_weight;
                    if delta_z.abs() > 0.002 {
                        local_transforms[root_idx].translation[2] += delta_z;
                        pushed += 1;
                    }
                }
            }
        }
    }
    pushed
}

/// RAGE native `rage::Mat34V` SIMD skeleton buffer entry (`64` bytes, 16-byte aligned).
/// Stores column-major basis vectors `[Right, Forward, Up, Pos]` as four `Vec4V` rows.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C, align(16))]
pub struct RageMat34V {
    pub right: [f32; 4],
    pub forward: [f32; 4],
    pub up: [f32; 4],
    pub pos: [f32; 4],
}

const _: () = assert!(core::mem::size_of::<RageMat34V>() == 64);

impl Default for RageMat34V {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl RageMat34V {
    pub const IDENTITY: Self = Self {
        right: [1.0, 0.0, 0.0, 0.0],
        forward: [0.0, 1.0, 0.0, 0.0],
        up: [0.0, 0.0, 1.0, 0.0],
        pos: [0.0, 0.0, 0.0, 1.0],
    };

    /// Convert RAGE 64-byte `Mat34V` into Backlot 48-byte row-major [`CrBoneMatrix3x4`].
    pub fn to_bone_matrix_3x4(&self) -> CrBoneMatrix3x4 {
        CrBoneMatrix3x4 {
            rows: [
                [self.right[0], self.forward[0], self.up[0], self.pos[0]],
                [self.right[1], self.forward[1], self.up[1], self.pos[1]],
                [self.right[2], self.forward[2], self.up[2], self.pos[2]],
            ],
        }
    }

    /// Convert Backlot [`CrBoneMatrix3x4`] into RAGE 64-byte SIMD `Mat34V`.
    pub fn from_bone_matrix_3x4(m: &CrBoneMatrix3x4) -> Self {
        Self {
            right: [m.rows[0][0], m.rows[1][0], m.rows[2][0], 0.0],
            forward: [m.rows[0][1], m.rows[1][1], m.rows[2][1], 0.0],
            up: [m.rows[0][2], m.rows[1][2], m.rows[2][2], 0.0],
            pos: [m.rows[0][3], m.rows[1][3], m.rows[2][3], 1.0],
        }
    }
}

impl Default for CrBoneMatrix3x4 {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl CrBoneMatrix3x4 {
    pub const IDENTITY: Self = Self {
        rows: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
    };

    /// Convert a `TransformPod` (`position` + `xyzw` quaternion) into a `CrBoneMatrix3x4`.
    pub fn from_transform_pod(tf: TransformPod) -> Self {
        let [qx, qy, qz, qw] = tf.rotation;
        let len_sq = qx * qx + qy * qy + qz * qz + qw * qw;
        let (x, y, z, w) = if len_sq.is_finite() && len_sq > 1e-12 {
            let inv = 1.0 / len_sq.sqrt();
            (qx * inv, qy * inv, qz * inv, qw * inv)
        } else {
            (0.0, 0.0, 0.0, 1.0)
        };

        let xx = x * x;
        let yy = y * y;
        let zz = z * z;
        let xy = x * y;
        let xz = x * z;
        let yz = y * z;
        let wx = w * x;
        let wy = w * y;
        let wz = w * z;

        Self {
            rows: [
                [
                    1.0 - 2.0 * (yy + zz),
                    2.0 * (xy - wz),
                    2.0 * (xz + wy),
                    tf.position[0],
                ],
                [
                    2.0 * (xy + wz),
                    1.0 - 2.0 * (xx + zz),
                    2.0 * (yz - wx),
                    tf.position[1],
                ],
                [
                    2.0 * (xz - wy),
                    2.0 * (yz + wx),
                    1.0 - 2.0 * (xx + yy),
                    tf.position[2],
                ],
            ],
        }
    }

    /// Extract a `TransformPod` (`position` + normalized `xyzw` quaternion) from this 3x4 matrix.
    pub fn to_transform_pod(&self) -> TransformPod {
        let m = &self.rows;
        let position = [m[0][3], m[1][3], m[2][3]];

        // Shepperd's method for numerically stable 3x3 rotation -> xyzw quaternion.
        let trace = m[0][0] + m[1][1] + m[2][2];
        let (x, y, z, w) = if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            (
                (m[2][1] - m[1][2]) / s,
                (m[0][2] - m[2][0]) / s,
                (m[1][0] - m[0][1]) / s,
                0.25 * s,
            )
        } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
            let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
            (
                0.25 * s,
                (m[0][1] + m[1][0]) / s,
                (m[0][2] + m[2][0]) / s,
                (m[2][1] - m[1][2]) / s,
            )
        } else if m[1][1] > m[2][2] {
            let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
            (
                (m[0][1] + m[1][0]) / s,
                0.25 * s,
                (m[1][2] + m[2][1]) / s,
                (m[0][2] - m[2][0]) / s,
            )
        } else {
            let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
            (
                (m[0][2] + m[2][0]) / s,
                (m[1][2] + m[2][1]) / s,
                0.25 * s,
                (m[1][0] - m[0][1]) / s,
            )
        };

        let len_sq = x * x + y * y + z * z + w * w;
        let rotation = if len_sq.is_finite() && len_sq > 1e-12 {
            let inv = 1.0 / len_sq.sqrt();
            [x * inv, y * inv, z * inv, w * inv]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };

        TransformPod { position, rotation }
    }

    /// Affine 3x4 multiplication `self * rhs` (parent * local).
    pub fn mul(&self, rhs: &Self) -> Self {
        let a = &self.rows;
        let b = &rhs.rows;
        let mut out = [[0.0f32; 4]; 3];
        for r in 0..3 {
            for c in 0..3 {
                out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
            }
            out[r][3] = a[r][0] * b[0][3] + a[r][1] * b[1][3] + a[r][2] * b[2][3] + a[r][3];
        }
        Self { rows: out }
    }
}

/// Engine-agnostic snapshot view of a RAGE `crSkeleton` pose buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct CrSkeletonPoseView {
    pub bone_count: usize,
    pub parent_indices: Vec<i16>,
    pub local_matrices: Vec<CrBoneMatrix3x4>,
    pub object_matrices: Vec<CrBoneMatrix3x4>,
    pub bone_ids: Vec<u16>,
}

/// World-space capsule collider injected into a target actor's character cloth solver.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClothColliderCapsule {
    pub start_world: [f32; 3],
    pub end_world: [f32; 3],
    pub radius_m: f32,
}

/// Euphoria / NaturalMotion velocity handoff payload for bone-level ragdoll blending.
#[derive(Debug, Clone, PartialEq)]
pub struct EuphoriaHandoffPayload {
    pub actor: EntityHandle,
    pub stiffness: f32,
    pub bone_velocities: Vec<(u16, [f32; 3], [f32; 3])>,
}

/// Contract governing how `crSkeleton::Update` hooks apply procedural bone overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrSkeletonHookContract {
    pub target_actor: EntityHandle,
    pub explicitly_driven_bones: Vec<u16>,
    pub preserve_physics_bones: bool,
    pub rebuild_object_space: bool,
}

/// Rebuild RAGE object-space bone matrices from parent indices and local-space matrices,
/// enforcing `object[i] = object[parent] * local[i]` even when `parent_indices` are out-of-order
/// (using memoized resolution with a cycle guard).
pub fn rebuild_object_matrices(
    parent_indices: &[i16],
    local_matrices: &[CrBoneMatrix3x4],
) -> Vec<CrBoneMatrix3x4> {
    let count = local_matrices.len();
    let mut object = vec![CrBoneMatrix3x4::IDENTITY; count];
    // state: 0 = unvisited, 1 = visiting (cycle guard), 2 = resolved
    let mut state = vec![0u8; count];

    fn resolve(
        idx: usize,
        parent_indices: &[i16],
        local_matrices: &[CrBoneMatrix3x4],
        object: &mut [CrBoneMatrix3x4],
        state: &mut [u8],
    ) {
        if state[idx] == 2 {
            return;
        }
        if state[idx] == 1 {
            // Cycle guard: fall back to local matrix.
            object[idx] = local_matrices[idx];
            state[idx] = 2;
            return;
        }
        state[idx] = 1;
        let parent_idx = parent_indices.get(idx).copied().unwrap_or(-1);
        let obj = if parent_idx >= 0 {
            let p = parent_idx as usize;
            if p < local_matrices.len() && p != idx {
                resolve(p, parent_indices, local_matrices, object, state);
                object[p].mul(&local_matrices[idx])
            } else {
                local_matrices[idx]
            }
        } else {
            local_matrices[idx]
        };
        object[idx] = obj;
        state[idx] = 2;
    }

    for i in 0..count {
        resolve(i, parent_indices, local_matrices, &mut object, &mut state);
    }
    object
}

/// Returns `true` when a secondary/physics/helper bone (`PH_*`, `MH_*`, `CLOTH_*`, `HAIR_*`,
/// `RB_*`, `SH_*`, `OH_*`, `GC_*`, `CP_*`) should be preserved by the native solver rather than
/// overwritten by procedural animation, unless its `bone_id` is present in `explicitly_driven_bones`.
pub fn should_preserve_physics_bone(
    bone_name: &str,
    explicitly_driven_bones: &[u16],
    bone_id: u16,
) -> bool {
    if explicitly_driven_bones.contains(&bone_id) {
        return false;
    }
    bone_name.starts_with("PH_")
        || bone_name.starts_with("MH_")
        || bone_name.starts_with("CLOTH_")
        || bone_name.starts_with("HAIR_")
        || bone_name.starts_with("RB_")
        || bone_name.starts_with("SH_")
        || bone_name.starts_with("OH_")
        || bone_name.starts_with("GC_")
        || bone_name.starts_with("CP_")
}

/// Two-pass `crSkeleton::Update` hook execution order matching RAGE 8/9 animation pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CrSkeletonPassOrder {
    /// Runs after clip evaluation, before matrix skinning and cloth simulation.
    PostAnimPreSkinning,
    /// Runs after RAGE's facial rig (`FACIAL_*`/`FB_*`) and `MH_*`/`RB_*` helper solver passes.
    PostFacialAndHelper,
}

/// Returns `true` if `bone_name` belongs to the post-facial / helper pass (`FACIAL_*`, `FB_*`,
/// `MH_*`, or `RB_*`).
pub fn is_post_facial_or_helper_bone(bone_name: &str) -> bool {
    bone_name.starts_with("FACIAL_")
        || bone_name.starts_with("FB_")
        || bone_name.starts_with("MH_")
        || bone_name.starts_with("RB_")
}

/// Splits procedural bone matrix writes into two passes so `FACIAL_*` and `MH_*` helper
/// bones are applied in `PostFacialAndHelper` without being clobbered by RAGE's facial pass.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CrSkeletonWriteBatch {
    pub post_anim_pre_skinning: Vec<(u16, CrBoneMatrix3x4)>,
    pub post_facial_and_helper: Vec<(u16, CrBoneMatrix3x4)>,
}

impl CrSkeletonWriteBatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.post_anim_pre_skinning.is_empty() && self.post_facial_and_helper.is_empty()
    }

    pub fn push(&mut self, bone_id: u16, bone_name: Option<&str>, matrix: CrBoneMatrix3x4) {
        if bone_name.is_some_and(is_post_facial_or_helper_bone) {
            self.post_facial_and_helper.push((bone_id, matrix));
        } else {
            self.post_anim_pre_skinning.push((bone_id, matrix));
        }
    }

    pub fn from_named_writes<'a>(
        writes: impl IntoIterator<Item = (u16, Option<&'a str>, CrBoneMatrix3x4)>,
    ) -> Self {
        let mut batch = Self::new();
        for (bone_id, bone_name, matrix) in writes {
            batch.push(bone_id, bone_name, matrix);
        }
        batch
    }

    pub fn writes_for_pass(&self, pass: CrSkeletonPassOrder) -> &[(u16, CrBoneMatrix3x4)] {
        match pass {
            CrSkeletonPassOrder::PostAnimPreSkinning => &self.post_anim_pre_skinning,
            CrSkeletonPassOrder::PostFacialAndHelper => &self.post_facial_and_helper,
        }
    }
}

/// Derive quantized `SkeletonMetrics` from a live `CrSkeletonPoseView` and entity `root` transform.
///
/// Transforms object-space bone matrices (`object_matrices`, or rebuilt from `local_matrices`
/// when `object_matrices` is shorter than `bone_ids`) into world-space `TransformPod`s and
/// delegates to `SkeletonMetrics::from_live_world_bones`.
pub fn derive_skeleton_metrics_from_cr_skeleton(
    view: &CrSkeletonPoseView,
    root: TransformPod,
) -> SkeletonMetrics {
    let rebuilt;
    let obj_mats: &[CrBoneMatrix3x4] = if view.object_matrices.len() >= view.bone_ids.len() {
        &view.object_matrices
    } else if view.local_matrices.len() >= view.bone_ids.len() {
        rebuilt = rebuild_object_matrices(&view.parent_indices, &view.local_matrices);
        &rebuilt
    } else {
        &view.object_matrices
    };

    let root_mat = CrBoneMatrix3x4::from_transform_pod(root);
    let world_bones: Vec<(u16, TransformPod)> = view
        .bone_ids
        .iter()
        .zip(obj_mats.iter())
        .map(|(&bone_id, obj)| (bone_id, root_mat.mul(obj).to_transform_pod()))
        .collect();

    SkeletonMetrics::from_live_world_bones(root, &world_bones)
}

/// Reconcile procedural pelvis root-motion delta against the entity's physics capsule center.
///
/// If the magnitude of `pelvis_delta` exceeds `max_capsule_offset_m`, the excess displacement
/// is transferred into `entity_world.position` and the residual pelvis delta is clamped to
/// `max_capsule_offset_m`, preserving `new_entity_world.position + residual == old_entity_world.position + pelvis_delta`.
pub fn reconcile_root_motion_with_entity_matrix(
    mut entity_world: TransformPod,
    pelvis_delta: [f32; 3],
    max_capsule_offset_m: f32,
) -> (TransformPod, [f32; 3]) {
    let valid_delta = pelvis_delta.iter().all(|v| v.is_finite());
    if !valid_delta {
        return (entity_world, [0.0, 0.0, 0.0]);
    }
    let max_off = if max_capsule_offset_m.is_finite() {
        max_capsule_offset_m.max(0.0)
    } else {
        0.0
    };

    let len_sq = pelvis_delta[0] * pelvis_delta[0]
        + pelvis_delta[1] * pelvis_delta[1]
        + pelvis_delta[2] * pelvis_delta[2];
    if len_sq <= max_off * max_off {
        return (entity_world, pelvis_delta);
    }

    let len = len_sq.sqrt();
    let scale = if len > 1e-8 { max_off / len } else { 0.0 };
    let residual = [
        pelvis_delta[0] * scale,
        pelvis_delta[1] * scale,
        pelvis_delta[2] * scale,
    ];
    let excess = [
        pelvis_delta[0] - residual[0],
        pelvis_delta[1] - residual[1],
        pelvis_delta[2] - residual[2],
    ];
    if entity_world.position.iter().all(|v| v.is_finite()) {
        entity_world.position[0] += excess[0];
        entity_world.position[1] += excess[1];
        entity_world.position[2] += excess[2];
    }
    (entity_world, residual)
}

/// Per-actor bone override batch queued for application inside `crSkeleton::Update`.
///
/// Keyed by both logical `actor` handle and live `(cr_skeleton_ptr, expected_bone_count)` so the
/// worker-thread `crSkeleton::Update` hook matches the exact live skeleton instance without
/// calling into script-fiber handle tables.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CrActorSkeletonOverride {
    pub actor: EntityHandle,
    pub cr_skeleton_ptr: usize,
    pub expected_bone_count: u16,
    pub skel_scale: f32,
    pub batch: CrSkeletonWriteBatch,
    pub resolved_layers: Vec<ResolvedPoseLayer>,
    pub self_collision: SelfCollisionArmIndices,
}

/// Snapshot of all procedural skeleton bone overrides published for one simulation tick.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CrSkeletonFrame {
    pub tick: u64,
    pub actors: Vec<CrActorSkeletonOverride>,
}

/// Lock-free / wait-free triple-buffered queue delivering [`CrSkeletonFrame`] batches from the
/// RAGE script fiber to the `crSkeleton::Update` worker thread(s).
#[derive(Debug, Default)]
pub struct CrSkeletonWriteQueue {
    inner: TripleBuffer<CrSkeletonFrame>,
    active_actor_count: AtomicUsize,
    last_additive_frame_tick: AtomicU64,
}

impl CrSkeletonWriteQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_published(&self) -> bool {
        self.inner.has_published()
    }

    /// ~3 ns single-atomic fast path consulted at the top of `crSkeleton::Update`.
    #[inline]
    pub fn has_active_overrides(&self) -> bool {
        self.active_actor_count.load(Ordering::Acquire) > 0
    }

    /// Clear all active overrides (e.g., when no animation or pose layer is active).
    pub fn clear(&self, tick: u64) {
        self.active_actor_count.store(0, Ordering::Release);
        let _ = self.inner.publish_with(|frame| {
            frame.tick = tick;
            frame.actors.clear();
        });
    }

    /// Clear and populate the producer back-buffer for `tick`, then swap it into `shared`.
    pub fn publish_tick(
        &self,
        tick: u64,
        fill: impl FnOnce(&mut Vec<CrActorSkeletonOverride>),
    ) -> bool {
        let mut published_count = 0usize;
        let ok = self.inner.publish_with(|frame| {
            frame.tick = tick;
            frame.actors.clear();
            fill(&mut frame.actors);
            published_count = frame.actors.len();
        });
        if ok {
            self.active_actor_count
                .store(published_count, Ordering::Release);
        }
        ok
    }

    /// Consume and inspect the latest published skeleton frame without blocking.
    pub fn consume_latest<R>(&self, f: impl FnOnce(&CrSkeletonFrame, bool) -> R) -> Option<R> {
        self.inner.consume_latest(f)
    }

    /// Apply pre-resolved [`ResolvedPoseLayer`]s for a live `crSkeleton*` pointer (`TransformV48`
    /// format) inside `crSkeleton::Update`. Zero allocations, zero locks.
    ///
    /// Returns `(matched_actor, bones_written, self_collision_spec)`.
    pub fn try_apply_for_transform_v_skeleton(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        pass: CrSkeletonPassOrder,
        is_fresh_pose: bool,
        local_transforms: &mut [RageTransformV],
    ) -> (bool, usize, Option<SelfCollisionArmIndices>) {
        if cr_skeleton_ptr == 0 || !self.has_active_overrides() {
            return (false, 0, None);
        }
        self.inner
            .consume_latest(|frame, _fresh| {
                let mut matched = false;
                let mut written = 0usize;
                let mut self_col: Option<SelfCollisionArmIndices> = None;
                for entry in &frame.actors {
                    if entry.cr_skeleton_ptr != cr_skeleton_ptr {
                        continue;
                    }
                    if entry.expected_bone_count != 0
                        && u32::from(entry.expected_bone_count) != total_bones
                    {
                        continue;
                    }
                    matched = true;
                    if entry.self_collision.enabled {
                        self_col = Some(entry.self_collision);
                    }
                    let prev_tick = self
                        .last_additive_frame_tick
                        .swap(frame.tick, Ordering::AcqRel);
                    let already_applied_additive =
                        !is_fresh_pose && prev_tick == frame.tick && frame.tick != 0;
                    written += apply_resolved_pose_layers_to_transform_v(
                        &entry.resolved_layers,
                        pass,
                        entry.skel_scale,
                        already_applied_additive,
                        local_transforms,
                    );
                }
                (matched, written, self_col)
            })
            .unwrap_or((false, 0, None))
    }

    /// Apply queued procedural matrices for `actor` in `pass` directly into a live `RageMat34V`
    /// skeleton buffer. Returns the number of bones written.
    pub fn try_apply_for_actor(
        &self,
        actor: EntityHandle,
        pass: CrSkeletonPassOrder,
        skeleton_matrices: &mut [RageMat34V],
    ) -> usize {
        if !self.inner.has_published() {
            return 0;
        }
        self.inner
            .consume_latest(|frame, _fresh| {
                let mut written = 0usize;
                for entry in &frame.actors {
                    if entry.actor != actor {
                        continue;
                    }
                    for &(bone_idx, ref mat3x4) in entry.batch.writes_for_pass(pass) {
                        let idx = bone_idx as usize;
                        if idx < skeleton_matrices.len() {
                            skeleton_matrices[idx] = RageMat34V::from_bone_matrix_3x4(mat3x4);
                            written += 1;
                        }
                    }
                }
                written
            })
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use core::f32::consts::{FRAC_PI_2, FRAC_PI_4};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    use super::*;

    #[test]
    fn cr_skeleton_write_queue_multi_thread_stress_is_monotonic_and_tear_free() {
        let queue = Arc::new(CrSkeletonWriteQueue::new());
        let done = Arc::new(AtomicBool::new(false));
        let actor = EntityHandle::new(42, 1);

        let q_prod = Arc::clone(&queue);
        let d_prod = Arc::clone(&done);
        let producer = std::thread::spawn(move || {
            for tick in 1..=5_000u64 {
                let val = tick as f32;
                let mut mat = CrBoneMatrix3x4::IDENTITY;
                mat.rows[0][3] = val;
                mat.rows[1][3] = val + 1.0;
                mat.rows[2][3] = val + 2.0;

                assert!(q_prod.publish_tick(tick, |actors| {
                    let mut batch = CrSkeletonWriteBatch::new();
                    batch.push(3, Some("SKEL_Spine0"), mat);
                    batch.push(1, Some("FACIAL_jaw"), mat);
                    actors.push(CrActorSkeletonOverride {
                        actor,
                        batch,
                        ..Default::default()
                    });
                }));
            }
            d_prod.store(true, Ordering::Release);
        });

        let mut last_tick = 0u64;
        let mut skeleton = [RageMat34V::IDENTITY; 8];
        let mut applied_samples = 0usize;
        while !done.load(Ordering::Acquire) || applied_samples == 0 {
            let written = queue.try_apply_for_actor(
                actor,
                CrSkeletonPassOrder::PostAnimPreSkinning,
                &mut skeleton,
            );
            if written > 0 {
                applied_samples += 1;
                assert_eq!(written, 1);
                let pos = skeleton[3].pos;
                assert_eq!(pos[1], pos[0] + 1.0);
                assert_eq!(pos[2], pos[0] + 2.0);
            }
            if let Some(tick) = queue.consume_latest(|f, _| f.tick) {
                assert!(tick >= last_tick, "tick went backwards: {tick} < {last_tick}");
                last_tick = tick;
            }
        }
        producer.join().expect("producer thread completes");
        assert_eq!(
            queue.consume_latest(|f, _| f.tick).expect("final consume"),
            5_000
        );
    }

    #[test]
    fn rest_pose_delta_retargeting_handles_arbitrary_bone_axis_roll() {
        // Suppose parent bone in RAGE is rolled 90 deg around Y (local +X points along -Z).
        let parent_rest_obj = Quat::from_rotation_y(FRAC_PI_2);
        let bone_rest_local = Quat::from_rotation_x(0.35);
        let bone_rest_obj = (parent_rest_obj * bone_rest_local).normalize();

        // 1) Identity canonical delta must reproduce exact live rest pose.
        let id_out = retarget_local_rotation(
            Quat::IDENTITY,
            bone_rest_local,
            parent_rest_obj,
            [0.0, 0.0, 0.0, 1.0],
            PoseLayerMode::Override,
            PoseRetargetMode::CanonicalDelta,
            1.0,
        )
        .expect("identity delta valid");
        assert!(
            id_out.angle_between(bone_rest_local) < 1e-4,
            "identity delta must preserve live rest pose"
        );

        // 2) 45 deg canonical Z yaw must rotate object-space orientation by +45 deg around +Z,
        // regardless of parent_rest_obj's arbitrary axis roll.
        let canon_yaw = Quat::from_rotation_z(FRAC_PI_4);
        let out_local = retarget_local_rotation(
            Quat::IDENTITY,
            bone_rest_local,
            parent_rest_obj,
            [canon_yaw.x, canon_yaw.y, canon_yaw.z, canon_yaw.w],
            PoseLayerMode::Override,
            PoseRetargetMode::CanonicalDelta,
            1.0,
        )
        .expect("yaw delta valid");
        let new_obj = (parent_rest_obj * out_local).normalize();
        let expected_obj = (Quat::from_rotation_z(FRAC_PI_4) * bone_rest_obj).normalize();
        assert!(
            new_obj.angle_between(expected_obj) < 1e-4,
            "object-space rotation must match exact +Z yaw despite parent bone roll"
        );
    }

    #[test]
    fn transform_v_queue_pointer_key_and_additive_idempotency_work() {
        let queue = CrSkeletonWriteQueue::new();
        assert!(!queue.has_active_overrides());

        let skel_ptr = 0x1234_5678usize;
        let delta_q = Quat::from_rotation_z(0.5);
        let layer = ResolvedPoseLayer {
            layer_id: 1,
            priority: 10,
            mode: PoseLayerMode::Additive,
            retarget: PoseRetargetMode::CanonicalDelta,
            pass: CrSkeletonPassOrder::PostAnimPreSkinning,
            weight: 1.0,
            writes: vec![ResolvedBoneWrite {
                bone_index: 2,
                engine_bone_id: 21030,
                local_rotation: Some([delta_q.x, delta_q.y, delta_q.z, delta_q.w]),
                local_translation: Some([12.0, 16.38, 0.0]), // unscaled cm BVH must be rejected!
                local_scale: None,
                rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                rest_local_pos: [0.0, 0.0, 0.95],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                weight: 1.0,
                apply_translation: true,
            }],
        };

        assert!(queue.publish_tick(77, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(1, 1),
                cr_skeleton_ptr: skel_ptr,
                expected_bone_count: 4,
                skel_scale: 1.0,
                batch: CrSkeletonWriteBatch::new(),
                resolved_layers: vec![layer],
                self_collision: SelfCollisionArmIndices::default(),
            });
        }));
        assert!(queue.has_active_overrides());

        let mut locals = [RageTransformV::IDENTITY; 4];
        // Wrong pointer -> no match.
        assert_eq!(
            queue.try_apply_for_transform_v_skeleton(
                0x9999,
                4,
                CrSkeletonPassOrder::PostAnimPreSkinning,
                false,
                &mut locals
            ),
            (false, 0, None)
        );
        // First call on frame 77 applies additive rotation once and rejects 16m unscaled translation.
        let (matched, written, _sc) = queue.try_apply_for_transform_v_skeleton(
            skel_ptr,
            4,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            false,
            &mut locals,
        );
        assert!(matched);
        assert_eq!(written, 1);
        assert!(locals[2].rotation_quat().angle_between(delta_q) < 1e-4);
        assert_eq!(locals[2].translation_vec3(), Vec3::ZERO);

        // Second non-fresh call on SAME frame 77 must NOT double-apply additive rotation!
        let (matched2, written2, _sc2) = queue.try_apply_for_transform_v_skeleton(
            skel_ptr,
            4,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            false,
            &mut locals,
        );
        assert!(matched2);
        assert_eq!(written2, 0);
        assert!(locals[2].rotation_quat().angle_between(delta_q) < 1e-4);

        // Fresh pose call (from FastPoseAndUpdate) on SAME frame 77 DOES re-apply onto fresh locals!
        locals = [RageTransformV::IDENTITY; 4];
        let (matched3, written3, _sc3) = queue.try_apply_for_transform_v_skeleton(
            skel_ptr,
            4,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            true,
            &mut locals,
        );
        assert!(matched3);
        assert_eq!(written3, 1);
        assert!(locals[2].rotation_quat().angle_between(delta_q) < 1e-4);

        queue.clear(78);
        assert!(!queue.has_active_overrides());
    }

    #[test]
    fn self_collision_pushes_penetrating_arm_outside_torso_capsule() {
        // Build a simple 6-bone hierarchy: 0=Pelvis, 1=Chest, 2=L_Shoulder, 3=L_Elbow, 4=L_Hand, 5=R_Dummy
        let mut locals = [RageTransformV::IDENTITY; 6];
        let mut objects = [RageTransformV::IDENTITY; 6];
        objects[0].translation = [0.0, 0.0, 0.0, 0.0]; // Pelvis
        objects[1].translation = [0.0, 0.0, 0.45, 0.0]; // Chest
        objects[2].translation = [-0.18, 0.0, 0.42, 0.0]; // L_Shoulder
        // Arm clipping straight into torso center (X=-0.04, Y=0.05)!
        objects[3].translation = [-0.08, 0.05, 0.20, 0.0]; // L_Elbow
        objects[4].translation = [-0.04, 0.05, 0.02, 0.0]; // L_Hand (inside torso radius 0.21+0.055=0.265m!)
        objects[5].translation = [0.50, 0.0, 0.20, 0.0]; // clear R arm

        let spec = SelfCollisionArmIndices {
            enabled: true,
            root_idx: 0,
            pelvis_idx: 0,
            chest_idx: 1,
            l_shoulder_parent_idx: -1,
            l_upper_arm_idx: 2,
            l_forearm_idx: 3,
            l_hand_idx: 4,
            r_shoulder_parent_idx: -1,
            r_upper_arm_idx: 5,
            r_forearm_idx: 5,
            r_hand_idx: 5,
            l_foot_idx: 0,
            r_foot_idx: 0,
            foot_floor_z: -0.90,
            foot_floor_clamp_enabled: false,
            torso_radius_m: 0.21,
            arm_radius_m: 0.055,
            blend_weight: 1.0,
        };

        let pushed = resolve_arm_torso_self_collision(&mut locals, &objects, &spec);
        assert_eq!(pushed, 1, "only penetrating left arm should be pushed out");
        let q_push = locals[2].rotation_quat();
        assert!(
            q_push.angle_between(Quat::IDENTITY) > 0.2,
            "shoulder must rotate outward to clear torso capsule"
        );
        // Apply q_push to elbow & hand relative to shoulder and verify clearance!
        let sh = objects[2].translation_vec3();
        let new_el = sh + q_push.mul_vec3(objects[3].translation_vec3() - sh);
        let new_hn = sh + q_push.mul_vec3(objects[4].translation_vec3() - sh);
        let (pt, pa) = closest_points_segments(
            Vec3::new(0.0, 0.0, -0.12),
            Vec3::new(0.0, 0.0, 0.45),
            new_el,
            new_hn,
        );
        let new_dist = (pa - pt).length();
        assert!(
            new_dist >= 0.25,
            "pushed arm must clear torso+gunbelt capsule, got {new_dist:.3}m"
        );
    }

    #[test]
    fn compute_live_rest_object_rotations_handles_composite_sub_skeletons() {
        let q0 = Quat::from_rotation_z(FRAC_PI_2);
        let q1 = Quat::from_rotation_x(FRAC_PI_2);
        let mut bones = vec![
            LiveRestBone {
                bone_index: 0,
                engine_bone_id: 0,
                parent_index: -1,
                default_rot: [q0.x, q0.y, q0.z, q0.w],
                default_pos: [0.0; 3],
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            },
            LiveRestBone {
                bone_index: 1,
                engine_bone_id: 100,
                parent_index: -1, // root of sub-skeleton 1, attached to bone 0!
                default_rot: [q1.x, q1.y, q1.z, q1.w],
                default_pos: [0.0; 3],
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            },
        ];
        compute_live_rest_object_rotations(&mut bones, &[(0, 1, None), (1, 1, Some(0))]);
        let p_obj = Quat::from_xyzw(
            bones[1].parent_rest_obj_rot[0],
            bones[1].parent_rest_obj_rot[1],
            bones[1].parent_rest_obj_rot[2],
            bones[1].parent_rest_obj_rot[3],
        );
        let b_obj = Quat::from_xyzw(
            bones[1].rest_obj_rot[0],
            bones[1].rest_obj_rot[1],
            bones[1].rest_obj_rot[2],
            bones[1].rest_obj_rot[3],
        );
        assert!(p_obj.angle_between(q0) < 1e-4);
        assert!(b_obj.angle_between((q0 * q1).normalize()) < 1e-4);
    }
}
