//! Engine-agnostic `crSkeleton` & RAGE 8/9 hook contracts for pose propagation,
//! generic multi-layer pose stacks (`Override` / `Additive`), rest-pose delta retargeting,
//! physics/cloth bone preservation, cloth collider injection, and Euphoria handoff.

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use backlot_bridge::{EntityHandle, SkeletonMetrics, TransformPod};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::triple_buffer::{SpmcReadGuard, SpmcSnapshotRing};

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
    /// Offset inside `crBoneData` to `const char* m_Name` (RDR2: `0x30`).
    pub bone_data_name_offset: usize,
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
            bone_data_name_offset: 0x30,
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
            bone_data_name_offset: 0,
            bone_data_id_offset: 0,
        }
    }

    /// Returns `true` when this layout has non-zero verified offsets safe for live probing.
    pub const fn is_verified(&self) -> bool {
        self.skel_total_bones_offset != 0
            && self.bone_data_stride >= 0x4C
            && self.bone_data_name_offset != 0
            && self.bone_data_name_offset < self.bone_data_stride
            && self.skel_data_num_bones_offset != 0
    }
}

/// RAGE `crFrame` track IDs verified from retail RDR2 (`crFrameData::Dof::m_Track`).
pub const CR_FRAME_TRACK_BONE_TRANSLATION: u8 = 0;
pub const CR_FRAME_TRACK_BONE_ROTATION: u8 = 1;
pub const CR_FRAME_TRACK_BONE_SCALE: u8 = 2;
pub const CR_FRAME_TRACK_MOVER_TRANSLATION: u8 = 5;
pub const CR_FRAME_TRACK_MOVER_ROTATION: u8 = 6;
/// Trailing 32 bytes of `crFrame::m_Buffer` reserved for the shared read-only `0xFF` sentinel
/// (`m_FrameSize - 0x20`) and shared discard/scratch slot (`m_FrameSize - 0x10`).
pub const CR_FRAME_SENTINEL_RESERVE_BYTES: usize = 0x20;

/// Data-driven struct layout specification for pre-expression `crFrame` injection inside
/// `crmtNodeExpressions::Task` and `crmtNodeExpression::Task`.
///
/// `gta6_rage9_unverified()` stays zeroed and fail-closed (`is_verified() == false`) until
/// Day-1 AddressLib verification populates it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrFrameLayoutSpec {
    pub exprs_task_buffer_offset: usize,
    pub exprs_task_creature_offset: usize,
    pub exprs_task_framedata_offset: usize,
    pub exprs_task_pose_entries_offset: usize,
    pub expr_task_buffer_offset: usize,
    pub expr_task_creature_offset: usize,
    pub expr_task_framedata_offset: usize,
    pub expr_task_pose_entries_offset: usize,
    pub creature_skeleton_offset: usize,
    pub framedata_dofs_offset: usize,
    pub framedata_num_dofs_offset: usize,
    pub framedata_frame_size_offset: usize,
    pub dof_stride: usize,
    pub dof_offset_field: usize,
    pub dof_id_field: usize,
    pub dof_track_field: usize,
    pub dof_type_field: usize,
    pub pose_entry_stride: usize,
    pub pose_entry_trans_read_offset: usize,
    pub pose_entry_rot_read_offset: usize,
    pub pose_entry_scale_read_offset: usize,
    pub pose_entry_trans_write_offset: usize,
    pub pose_entry_rot_write_offset: usize,
    pub pose_entry_scale_write_offset: usize,
    pub track_bone_translation: u8,
    pub track_bone_rotation: u8,
    pub track_bone_scale: u8,
    pub track_mover_translation: u8,
    pub track_mover_rotation: u8,
}

impl CrFrameLayoutSpec {
    /// Instruction-verified retail RDR2 (`RAGE 8`) `crFrame` & expression task layout.
    pub const fn rdr2_rage8() -> Self {
        Self {
            exprs_task_buffer_offset: 0x28,
            exprs_task_creature_offset: 0x30,
            exprs_task_framedata_offset: 0x38,
            exprs_task_pose_entries_offset: 0x40,
            expr_task_buffer_offset: 0x28,
            expr_task_creature_offset: 0x38,
            expr_task_framedata_offset: 0x40,
            expr_task_pose_entries_offset: 0x58,
            creature_skeleton_offset: 0x50,
            framedata_dofs_offset: 0x00,
            framedata_num_dofs_offset: 0x2C,
            framedata_frame_size_offset: 0x3A,
            dof_stride: 0x06,
            dof_offset_field: 0x00,
            dof_id_field: 0x02,
            dof_track_field: 0x04,
            dof_type_field: 0x05,
            pose_entry_stride: 0x10,
            pose_entry_trans_read_offset: 0x00,
            pose_entry_rot_read_offset: 0x02,
            pose_entry_scale_read_offset: 0x04,
            pose_entry_trans_write_offset: 0x06,
            pose_entry_rot_write_offset: 0x08,
            pose_entry_scale_write_offset: 0x0A,
            track_bone_translation: CR_FRAME_TRACK_BONE_TRANSLATION,
            track_bone_rotation: CR_FRAME_TRACK_BONE_ROTATION,
            track_bone_scale: CR_FRAME_TRACK_BONE_SCALE,
            track_mover_translation: CR_FRAME_TRACK_MOVER_TRANSLATION,
            track_mover_rotation: CR_FRAME_TRACK_MOVER_ROTATION,
        }
    }

    /// Fail-closed unverified GTA VI (`RAGE 9`) placeholder layout (zeroed offsets).
    pub const fn gta6_rage9_unverified() -> Self {
        Self {
            exprs_task_buffer_offset: 0,
            exprs_task_creature_offset: 0,
            exprs_task_framedata_offset: 0,
            exprs_task_pose_entries_offset: 0,
            expr_task_buffer_offset: 0,
            expr_task_creature_offset: 0,
            expr_task_framedata_offset: 0,
            expr_task_pose_entries_offset: 0,
            creature_skeleton_offset: 0,
            framedata_dofs_offset: 0,
            framedata_num_dofs_offset: 0,
            framedata_frame_size_offset: 0,
            dof_stride: 0,
            dof_offset_field: 0,
            dof_id_field: 0,
            dof_track_field: 0,
            dof_type_field: 0,
            pose_entry_stride: 0,
            pose_entry_trans_read_offset: 0,
            pose_entry_rot_read_offset: 0,
            pose_entry_scale_read_offset: 0,
            pose_entry_trans_write_offset: 0,
            pose_entry_rot_write_offset: 0,
            pose_entry_scale_write_offset: 0,
            track_bone_translation: 0,
            track_bone_rotation: 0,
            track_bone_scale: 0,
            track_mover_translation: 0,
            track_mover_rotation: 0,
        }
    }

    /// Returns `true` only when all critical `crFrame` offsets are non-zero and structurally sound.
    pub const fn is_verified(&self) -> bool {
        self.exprs_task_buffer_offset != 0
            && self.exprs_task_creature_offset != 0
            && self.exprs_task_framedata_offset != 0
            && self.expr_task_framedata_offset != 0
            && self.creature_skeleton_offset != 0
            && self.framedata_frame_size_offset != 0
            && self.dof_stride >= 6
            && self.pose_entry_stride >= 0x0C
    }
}

/// Summary returned by pre-expression Stage 1 `crFrame::m_Buffer` injection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CrFrameInjectionResult {
    pub dofs_written: usize,
    pub bone_writes_complete: usize,
    pub bone_writes_fallback: usize,
    pub mover_tracks_zeroed: usize,
    /// `true` when every `PostAnimPreSkinning` bone write was satisfied in `m_Buffer` (no missing
    /// DOFs and no uninjected `local_scale`), allowing Stage 2 to skip `PostAnimPreSkinning`.
    pub all_pre_skin_covered: bool,
}

/// Composition mode for a [`ResolvedPoseLayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PoseLayerMode {
    /// Blend from the current animated bone pose toward the layer's target pose (`slerp`/`lerp`).
    Override,
    /// Compose the layer's delta rotation/translation on top of the current animated bone pose
    /// (ideal for breathing, recoil, look-at, lipsync, combat upper-body, physics jiggle).
    Additive,
}

/// Retargeting coordinate convention for a [`ResolvedPoseLayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PoseRetargetMode {
    /// Backlot canonical `z_up_rh` (`+X` left, `-Y` forward, `+Z` up) rest-pose delta (used by
    /// `.bclip` & Blender exports). Conjugated by the auto-detected `canon_to_rest_obj_rot`
    /// cardinal alignment into `crSkeletonData` rest object space and by live `Q_rest_obj[parent]`.
    CanonicalDelta,
    /// Direct engine-native local bone SQT (for engine-space IK/physics/custom rigs).
    EngineLocalRaw,
}

/// Default canonical-to-rest-object alignment quaternion (`R_z(π)`) matching `+Y`-forward
/// rest poses (`L_UpperArm = -X`), used as the backward-compatible fallback when a live
/// skeleton's rest-pose facing cannot be detected or a synthetic layer leaves
/// `canon_to_rest_obj_rot` zero/uninitialized.
pub const DEFAULT_CANON_TO_REST_OBJ_ROT: [f32; 4] = [0.0, 0.0, 1.0, 0.0];

/// Live rest-pose metadata for one bone discovered dynamically from `crSkeletonData`.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveRestBone {
    pub bone_index: u16,
    pub engine_bone_id: u16,
    pub parent_index: i16,
    /// Dynamic `crBoneData::m_Name` string (`<= 96` ASCII bytes read safely under SEH).
    pub name: String,
    pub default_rot: [f32; 4],
    pub default_pos: [f32; 3],
    /// Cumulative rest-pose object-space orientation of THIS bone (`Q_rest_obj[i]`).
    pub rest_obj_rot: [f32; 4],
    /// Cumulative rest-pose object-space orientation of THIS bone's PARENT (`Q_rest_obj[parent]`).
    pub parent_rest_obj_rot: [f32; 4],
    /// Virtual T-pose retargeting local rest rotation (defaults to `default_rot`; straightened
    /// for A-pose / bent-limb rigs by [`compute_live_tpose_retarget_frames`]).
    pub retarget_rest_local_rot: [f32; 4],
    /// Virtual T-pose cumulative object-space orientation of THIS bone's PARENT (defaults to
    /// `parent_rest_obj_rot`; updated top-down by [`compute_live_tpose_retarget_frames`]).
    pub retarget_parent_rest_obj_rot: [f32; 4],
    /// Virtual T-pose cumulative object-space orientation of THIS bone (`Q_virt_obj[i]` in
    /// `crSkeletonData` rest object space). Defaults to `rest_obj_rot` and is updated by
    /// [`compute_live_tpose_retarget_frames`]. This is the single bijective rest frame shared by
    /// writes (`crSkeleton::Update`), reads (`sample_live_world_bones_fast`), and 6-DoF solves
    /// (`apply_live_six_dof_effectors`) after pre-alignment by `rest_root_to_live_root`.
    pub retarget_obj_rot: [f32; 4],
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
    /// Cardinal Z-yaw alignment quaternion (`[x, y, z, w]`) mapping Backlot canonical
    /// `z_up_rh` (`+X = Left`, `-Y = Forward`, `+Z = Up`) into this skeleton's `crSkeletonData`
    /// rest object space. Zero/uninitialized falls back safely to `R_z(π)` (`[0, 0, 1, 0]`).
    pub canon_to_rest_obj_rot: [f32; 4],
    pub writes: Vec<ResolvedBoneWrite>,
}

/// Auto-detect the exact cardinal Z-yaw alignment quaternion mapping Backlot canonical
/// `z_up_rh` (`+X = Left`, `-Y = Forward`, `+Z = Up`) into a live skeleton's `crSkeletonData`
/// rest object space from live rest-pose shoulder positions `(L_UpperArm, R_UpperArm)`.
///
/// - If `L_UpperArm.x > R_UpperArm.x` (e.g. RDR2 `-Y`-forward rest pose): returns `Quat::IDENTITY` (`0°`).
/// - If `L_UpperArm.x < R_UpperArm.x` (e.g. `+Y`-forward rest pose): returns `R_z(π)` (`180°`).
/// - Also handles `±90°` custom rigs cleanly by snapping `atan2(dy, dx)` to nearest 90° cardinal.
/// - If inputs are non-finite or `XY` separation `< 0.05 m`, returns `R_z(π)` as a safe fallback.
#[inline]
pub fn detect_canon_to_rest_obj_rot(l_shoulder_rest: Vec3, r_shoulder_rest: Vec3) -> Quat {
    let fallback = Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT);
    if !l_shoulder_rest.is_finite() || !r_shoulder_rest.is_finite() {
        return fallback;
    }
    let dx = l_shoulder_rest.x - r_shoulder_rest.x;
    let dy = l_shoulder_rest.y - r_shoulder_rest.y;
    let sep_xy_sq = dx * dx + dy * dy;
    if !sep_xy_sq.is_finite() || sep_xy_sq < 0.05 * 0.05 {
        return fallback;
    }
    let yaw = dy.atan2(dx);
    let quadrant = (yaw / core::f32::consts::FRAC_PI_2).round() as i32;
    match quadrant.rem_euclid(4) {
        0 => Quat::IDENTITY,
        1 => Quat::from_rotation_z(core::f32::consts::FRAC_PI_2),
        2 => fallback,
        _ => Quat::from_rotation_z(-core::f32::consts::FRAC_PI_2),
    }
}

#[inline]
fn sanitize_canon_to_rest_obj_rot(canon_to_rest_obj: Quat) -> Quat {
    if canon_to_rest_obj.is_finite() && canon_to_rest_obj.length_squared() > 1e-10 {
        canon_to_rest_obj.normalize()
    } else {
        Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT)
    }
}

/// Convert a canonical Backlot `z_up_rh` (`+X` left, `-Y` forward, `+Z` up) delta quaternion into
/// a live skeleton's `crSkeletonData` rest object space via conjugation by `canon_to_rest_obj`:
/// `(q_align * q_canon_norm * q_align.conjugate()).normalize()`.
///
/// If `canon_to_rest_obj` is non-finite or zero/uninitialized (`len_sq <= 1e-10`), falls back
/// safely to `R_z(π)`.
#[inline]
pub fn canonical_quat_to_rest_obj_delta(
    q_canon: [f32; 4],
    canon_to_rest_obj: Quat,
) -> Option<Quat> {
    let q = Quat::from_xyzw(q_canon[0], q_canon[1], q_canon[2], q_canon[3]);
    if !q.is_finite() || q.length_squared() <= 1e-10 {
        return None;
    }
    let q_canon_norm = q.normalize();
    let q_align = sanitize_canon_to_rest_obj_rot(canon_to_rest_obj);
    Some((q_align * q_canon_norm * q_align.conjugate()).normalize())
}

/// Convert a canonical Backlot `z_up_rh` (`+X` left, `-Y` forward, `+Z` up) displacement vector
/// into a live skeleton's `crSkeletonData` rest object space via `q_align.mul_vec3(v_canon)`.
///
/// If `canon_to_rest_obj` is non-finite or zero/uninitialized (`len_sq <= 1e-10`), falls back
/// safely to `R_z(π)`.
#[inline]
pub fn canonical_vec_to_rest_obj_delta(
    v_canon: [f32; 3],
    canon_to_rest_obj: Quat,
) -> Option<Vec3> {
    let v = Vec3::from_array(v_canon);
    if !v.is_finite() {
        return None;
    }
    let q_align = sanitize_canon_to_rest_obj_rot(canon_to_rest_obj);
    Some(q_align.mul_vec3(v))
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

/// Compute the retargeted local bone quaternion for a single bone write using an explicit
/// `canon_to_rest_obj` alignment quaternion mapping Backlot canonical `z_up_rh` into the live
/// skeleton's `crSkeletonData` rest object space.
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
#[allow(clippy::too_many_arguments)]
pub fn retarget_local_rotation_with_align(
    anim_local: Quat,
    rest_local: Quat,
    parent_rest_obj: Quat,
    raw_input_quat: [f32; 4],
    mode: PoseLayerMode,
    retarget: PoseRetargetMode,
    weight: f32,
    canon_to_rest_obj: Quat,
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
            let mut delta_obj = canonical_quat_to_rest_obj_delta(raw_input_quat, canon_to_rest_obj)?;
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

/// Compute the retargeted local bone quaternion for a single bone write assuming legacy `+Y`-forward
/// (`R_z(π)`) rest object space. Prefer [`retarget_local_rotation_with_align`] with an auto-detected
/// `canon_to_rest_obj` quaternion for live skeletons.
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
    retarget_local_rotation_with_align(
        anim_local,
        rest_local,
        parent_rest_obj,
        raw_input_quat,
        mode,
        retarget,
        weight,
        Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT),
    )
}

/// Compute a safely clamped retargeted local translation for a single bone write using an explicit
/// `canon_to_rest_obj` alignment quaternion mapping Backlot canonical `z_up_rh` into the live
/// skeleton's `crSkeletonData` rest object space.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn retarget_local_translation_with_align(
    anim_local_pos: Vec3,
    rest_local_pos: Vec3,
    parent_rest_obj: Quat,
    raw_input_delta: [f32; 3],
    skel_scale: f32,
    mode: PoseLayerMode,
    retarget: PoseRetargetMode,
    weight: f32,
    canon_to_rest_obj: Quat,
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
            let mut delta_obj = canonical_vec_to_rest_obj_delta(raw_input_delta, canon_to_rest_obj)?;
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

/// Compute a safely clamped retargeted local translation for a single bone write assuming legacy
/// `+Y`-forward (`R_z(π)`) rest object space. Prefer [`retarget_local_translation_with_align`] with
/// an auto-detected `canon_to_rest_obj` quaternion for live skeletons.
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
    retarget_local_translation_with_align(
        anim_local_pos,
        rest_local_pos,
        parent_rest_obj,
        raw_input_delta,
        skel_scale,
        mode,
        retarget,
        weight,
        Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT),
    )
}

/// Number of 64-bit words in the Stage-1 pre-expression bone coverage bitmask (`20 * 64 = 1280`
/// bones, covering Arthur's full 1,050-bone skeleton including `SKEL_R_UpperArm=280`,
/// `SKEL_R_Forearm=281`, `SKEL_R_Hand=282`, right-hand fingers, and `762+` facial bones).
pub const STAGE1_BONE_MASK_WORDS: usize = 20;
/// Maximum bone index tracked by [`Stage1BoneMask`] (exclusive).
pub const STAGE1_BONE_MASK_MAX_BONES: usize = STAGE1_BONE_MASK_WORDS * 64;
/// Fixed-size zero-allocation bitmask tracking up to `1,280` Stage-1 `crFrame` bone writes.
pub type Stage1BoneMask = [u64; STAGE1_BONE_MASK_WORDS];

#[inline]
fn bone_mask_contains(mask: &Stage1BoneMask, bone_idx: usize) -> bool {
    if bone_idx >= STAGE1_BONE_MASK_MAX_BONES {
        return false;
    }
    (mask[bone_idx / 64] & (1u64 << (bone_idx % 64))) != 0
}

#[inline]
fn bone_mask_set(mask: &mut Stage1BoneMask, bone_idx: usize) {
    if bone_idx < STAGE1_BONE_MASK_MAX_BONES {
        mask[bone_idx / 64] |= 1u64 << (bone_idx % 64);
    }
}

#[inline]
fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    if end > bytes.len() {
        return None;
    }
    Some(u16::from_le_bytes([bytes[off], bytes[off + 1]]))
}

#[inline]
fn is_safe_cr_frame_slot(off: usize, safe_write_limit: usize) -> bool {
    off < safe_write_limit && off.saturating_add(16) <= safe_write_limit
}

#[inline]
fn read_cr_frame_vec4_if_valid(buf: &[u8], off: usize, safe_limit: usize) -> Option<[f32; 4]> {
    if !is_safe_cr_frame_slot(off, safe_limit) {
        return None;
    }
    let w0 = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]);
    let w1 = u32::from_le_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]]);
    let w2 = u32::from_le_bytes([buf[off + 8], buf[off + 9], buf[off + 10], buf[off + 11]]);
    let w3 = u32::from_le_bytes([buf[off + 12], buf[off + 13], buf[off + 14], buf[off + 15]]);
    // RAGE marks unset/invalid `crFrame` DOFs with all-`0xFF` sentinel words (`0xFFFF_FFFF`).
    if w0 == u32::MAX && w1 == u32::MAX && w2 == u32::MAX && w3 == u32::MAX {
        return None;
    }
    let v = [
        f32::from_bits(w0),
        f32::from_bits(w1),
        f32::from_bits(w2),
        f32::from_bits(w3),
    ];
    v[..3].iter().all(|x| x.is_finite()).then_some(v)
}

#[inline]
fn write_cr_frame_vec4_safe(
    buf: &mut [u8],
    off: usize,
    safe_write_limit: usize,
    val: [f32; 4],
) -> bool {
    if !is_safe_cr_frame_slot(off, safe_write_limit) {
        return false;
    }
    buf[off..off + 4].copy_from_slice(&val[0].to_bits().to_le_bytes());
    buf[off + 4..off + 8].copy_from_slice(&val[1].to_bits().to_le_bytes());
    buf[off + 8..off + 12].copy_from_slice(&val[2].to_bits().to_le_bytes());
    buf[off + 12..off + 16].copy_from_slice(&val[3].to_bits().to_le_bytes());
    true
}

#[inline]
fn find_dof_offset_in_framedata(
    dofs_bytes: &[u8],
    num_dofs: usize,
    layout: &CrFrameLayoutSpec,
    target_track: u8,
    target_bone_id: u16,
) -> Option<usize> {
    let max_dofs = num_dofs.min(dofs_bytes.len() / layout.dof_stride).min(4096);
    for i in 0..max_dofs {
        let base = i * layout.dof_stride;
        if dofs_bytes[base + layout.dof_track_field] == target_track {
            if let Some(id) = read_u16_le(dofs_bytes, base + layout.dof_id_field) {
                if id == target_bone_id {
                    return read_u16_le(dofs_bytes, base + layout.dof_offset_field).map(usize::from);
                }
            }
        }
    }
    None
}

#[inline]
fn bone_mask_clear(mask: &mut Stage1BoneMask, bone_idx: usize) {
    if bone_idx < STAGE1_BONE_MASK_MAX_BONES {
        mask[bone_idx / 64] &= !(1u64 << (bone_idx % 64));
    }
}

/// Stage 1 pre-expression `crFrame::m_Buffer` injector (zero heap allocations, zero `Drop` locals;
/// safe inside `seh::try_seh` on `sysTaskManager` worker threads).
///
/// Writes `CrSkeletonPassOrder::PostAnimPreSkinning` layers into `frame_buffer` **before** RAGE
/// evaluates `crExpressions` (gunbelts, holsters, satchels, coat physics, muscle/helper bones).
///
/// **Write safety invariants**:
/// - Never writes to `read_off` (`pose_entry + 0x00..+0x04`).
/// - Never writes to `write_off >= m_FrameSize - 0x20` (`m_FrameSize - 0x20` is the shared
///   read-only `0xFF` sentinel; `m_FrameSize - 0x10` is the shared scratch/discard slot).
/// - Any bone whose DOF is absent from `crFrame`, or any `local_scale` write, or any
///   `PostFacialAndHelper` layer falls through cleanly to Stage 2.
/// - When `zero_mover_tracks` is `true`, zeroes `kTrackMoverTranslation` (track 5) and
///   `kTrackMoverRotation` (track 6) if safely present in `dofs_bytes`.
#[allow(clippy::too_many_arguments)]
pub fn apply_resolved_pose_layers_to_cr_frame_buffer(
    layers: &[ResolvedPoseLayer],
    skel_scale: f32,
    already_applied_additive_this_frame: bool,
    zero_mover_tracks: bool,
    layout: &CrFrameLayoutSpec,
    frame_buffer: &mut [u8],
    pose_entries: Option<&[u8]>,
    dofs_bytes: Option<&[u8]>,
    num_dofs: usize,
    written_rot_mask: &mut Stage1BoneMask,
    written_trans_mask: &mut Stage1BoneMask,
) -> CrFrameInjectionResult {
    apply_resolved_pose_layers_to_cr_frame_buffer_with_skip(
        layers,
        skel_scale,
        already_applied_additive_this_frame,
        zero_mover_tracks,
        layout,
        frame_buffer,
        pose_entries,
        dofs_bytes,
        num_dofs,
        None,
        None,
        written_rot_mask,
        written_trans_mask,
    )
}

/// Variant of [`apply_resolved_pose_layers_to_cr_frame_buffer`] that skips bones already written
/// into the same `crFrame` buffer by an earlier expression sub-task on the same frame.
#[allow(clippy::too_many_arguments)]
pub fn apply_resolved_pose_layers_to_cr_frame_buffer_with_skip(
    layers: &[ResolvedPoseLayer],
    skel_scale: f32,
    already_applied_additive_this_frame: bool,
    zero_mover_tracks: bool,
    layout: &CrFrameLayoutSpec,
    frame_buffer: &mut [u8],
    pose_entries: Option<&[u8]>,
    dofs_bytes: Option<&[u8]>,
    num_dofs: usize,
    skip_rot_mask: Option<&Stage1BoneMask>,
    skip_trans_mask: Option<&Stage1BoneMask>,
    written_rot_mask: &mut Stage1BoneMask,
    written_trans_mask: &mut Stage1BoneMask,
) -> CrFrameInjectionResult {
    let mut res = CrFrameInjectionResult::default();
    if !layout.is_verified() || frame_buffer.len() <= CR_FRAME_SENTINEL_RESERVE_BYTES {
        return res;
    }
    let safe_write_limit = frame_buffer.len() - CR_FRAME_SENTINEL_RESERVE_BYTES;
    let mut saw_pre_skin_write = false;
    let mut failed_rot_mask = [0u64; STAGE1_BONE_MASK_WORDS];
    let mut failed_trans_mask = [0u64; STAGE1_BONE_MASK_WORDS];

    for layer in layers {
        if layer.pass != CrSkeletonPassOrder::PostAnimPreSkinning {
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
        let canon_to_rest_obj =
            sanitize_canon_to_rest_obj_rot(Quat::from_array(layer.canon_to_rest_obj_rot));

        for w_entry in &layer.writes {
            let effective_w = if w_entry.weight.is_finite() {
                (w_entry.weight * layer_w).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if effective_w <= 0.0 {
                continue;
            }
            saw_pre_skin_write = true;

            let bone_idx = w_entry.bone_index as usize;
            let parent_obj = Quat::from_xyzw(
                w_entry.parent_rest_obj_rot[0],
                w_entry.parent_rest_obj_rot[1],
                w_entry.parent_rest_obj_rot[2],
                w_entry.parent_rest_obj_rot[3],
            );

            // Resolve `(read_off, write_off)` for trans and rot via `pose_entries` (O(1))
            // or fallback scan of `crFrameData::m_Dofs` when `pose_entries` is absent.
            let (trans_offs, rot_offs) = if let Some(pe) = pose_entries {
                if let Some(base) = bone_idx.checked_mul(layout.pose_entry_stride) {
                    if base + layout.pose_entry_stride <= pe.len() {
                        let tr = read_u16_le(pe, base + layout.pose_entry_trans_read_offset)
                            .map(usize::from);
                        let rr = read_u16_le(pe, base + layout.pose_entry_rot_read_offset)
                            .map(usize::from);
                        let tw = read_u16_le(pe, base + layout.pose_entry_trans_write_offset)
                            .map(usize::from);
                        let rw = read_u16_le(pe, base + layout.pose_entry_rot_write_offset)
                            .map(usize::from);
                        ((tr, tw), (rr, rw))
                    } else {
                        ((None, None), (None, None))
                    }
                } else {
                    ((None, None), (None, None))
                }
            } else if let Some(dofs) = dofs_bytes {
                let to = find_dof_offset_in_framedata(
                    dofs,
                    num_dofs,
                    layout,
                    layout.track_bone_translation,
                    w_entry.engine_bone_id,
                );
                let ro = find_dof_offset_in_framedata(
                    dofs,
                    num_dofs,
                    layout,
                    layout.track_bone_rotation,
                    w_entry.engine_bone_id,
                );
                ((to, to), (ro, ro))
            } else {
                ((None, None), (None, None))
            };

            let mut entry_complete = true;

            if let Some(rot_in) = w_entry.local_rotation {
                let already_covered_rot =
                    skip_rot_mask.is_some_and(|m| bone_mask_contains(m, bone_idx));
                if already_covered_rot {
                    bone_mask_set(written_rot_mask, bone_idx);
                } else {
                    let rest_loc = Quat::from_xyzw(
                        w_entry.rest_local_rot[0],
                        w_entry.rest_local_rot[1],
                        w_entry.rest_local_rot[2],
                        w_entry.rest_local_rot[3],
                    );
                    let cur_q = rot_offs
                        .0
                        .and_then(|ro| {
                            read_cr_frame_vec4_if_valid(frame_buffer, ro, safe_write_limit)
                        })
                        .map(|q| Quat::from_xyzw(q[0], q[1], q[2], q[3]))
                        .filter(|q| q.is_finite() && q.length_squared() > 1e-10)
                        .unwrap_or(rest_loc);
                    let writable_rot = rot_offs
                        .1
                        .filter(|&wo| is_safe_cr_frame_slot(wo, safe_write_limit));
                    if let Some(wo) = writable_rot {
                        if let Some(new_q) = retarget_local_rotation_with_align(
                            cur_q,
                            rest_loc,
                            parent_obj,
                            rot_in,
                            layer.mode,
                            layer.retarget,
                            effective_w,
                            canon_to_rest_obj,
                        ) {
                            if write_cr_frame_vec4_safe(
                                frame_buffer,
                                wo,
                                safe_write_limit,
                                [new_q.x, new_q.y, new_q.z, new_q.w],
                            ) {
                                res.dofs_written += 1;
                                if !bone_mask_contains(&failed_rot_mask, bone_idx) {
                                    bone_mask_set(written_rot_mask, bone_idx);
                                }
                            } else {
                                entry_complete = false;
                                bone_mask_set(&mut failed_rot_mask, bone_idx);
                                bone_mask_clear(written_rot_mask, bone_idx);
                            }
                        }
                    } else {
                        entry_complete = false;
                        bone_mask_set(&mut failed_rot_mask, bone_idx);
                        bone_mask_clear(written_rot_mask, bone_idx);
                    }
                }
            }

            if w_entry.apply_translation {
                if let Some(pos_in) = w_entry.local_translation {
                    let already_covered_trans =
                        skip_trans_mask.is_some_and(|m| bone_mask_contains(m, bone_idx));
                    if already_covered_trans {
                        bone_mask_set(written_trans_mask, bone_idx);
                    } else {
                        let rest_pos = Vec3::from_array(w_entry.rest_local_pos);
                        let cur_p = trans_offs
                            .0
                            .and_then(|to| {
                                read_cr_frame_vec4_if_valid(frame_buffer, to, safe_write_limit)
                            })
                            .map(|v| Vec3::new(v[0], v[1], v[2]))
                            .filter(|v| v.is_finite())
                            .unwrap_or(rest_pos);
                        let writable_trans = trans_offs
                            .1
                            .filter(|&wo| is_safe_cr_frame_slot(wo, safe_write_limit));
                        if let Some(wo) = writable_trans {
                            if let Some(new_p) = retarget_local_translation_with_align(
                                cur_p,
                                rest_pos,
                                parent_obj,
                                pos_in,
                                skel_scale,
                                layer.mode,
                                layer.retarget,
                                effective_w,
                                canon_to_rest_obj,
                            ) {
                                if write_cr_frame_vec4_safe(
                                    frame_buffer,
                                    wo,
                                    safe_write_limit,
                                    [new_p.x, new_p.y, new_p.z, 0.0],
                                ) {
                                    res.dofs_written += 1;
                                    if !bone_mask_contains(&failed_trans_mask, bone_idx) {
                                        bone_mask_set(written_trans_mask, bone_idx);
                                    }
                                } else {
                                    entry_complete = false;
                                    bone_mask_set(&mut failed_trans_mask, bone_idx);
                                    bone_mask_clear(written_trans_mask, bone_idx);
                                }
                            }
                        } else {
                            entry_complete = false;
                            bone_mask_set(&mut failed_trans_mask, bone_idx);
                            bone_mask_clear(written_trans_mask, bone_idx);
                        }
                    }
                }
            }

            // Any `local_scale` write falls through cleanly to Stage 2 (`RageTransformV::scale`)
            // so `crFrame` never needs bone-scale DOFs and additive scales are never double-applied.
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
                    entry_complete = false;
                }
            }

            if entry_complete {
                res.bone_writes_complete += 1;
            } else {
                res.bone_writes_fallback += 1;
            }
        }
    }

    // When a full-body Backlot layer owns the actor's root/pelvis, zero mover translation (track 5)
    // and mover rotation (track 6) inside `crFrame` so vanilla locomotion mover deltas never fight
    // Backlot scene alignment.
    if zero_mover_tracks {
        if let Some(dofs) = dofs_bytes {
            let max_dofs = num_dofs.min(dofs.len() / layout.dof_stride).min(4096);
            for i in 0..max_dofs {
                let base = i * layout.dof_stride;
                let track = dofs[base + layout.dof_track_field];
                if track == layout.track_mover_translation {
                    if let Some(off) =
                        read_u16_le(dofs, base + layout.dof_offset_field).map(usize::from)
                    {
                        if write_cr_frame_vec4_safe(
                            frame_buffer,
                            off,
                            safe_write_limit,
                            [0.0, 0.0, 0.0, 0.0],
                        ) {
                            res.mover_tracks_zeroed += 1;
                        }
                    }
                } else if track == layout.track_mover_rotation {
                    if let Some(off) =
                        read_u16_le(dofs, base + layout.dof_offset_field).map(usize::from)
                    {
                        if write_cr_frame_vec4_safe(
                            frame_buffer,
                            off,
                            safe_write_limit,
                            [0.0, 0.0, 0.0, 1.0],
                        ) {
                            res.mover_tracks_zeroed += 1;
                        }
                    }
                }
            }
        }
    }

    res.all_pre_skin_covered = saw_pre_skin_write && res.bone_writes_fallback == 0;
    res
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
    apply_resolved_pose_layers_to_transform_v_with_skip_mask(
        layers,
        pass,
        skel_scale,
        already_applied_additive_this_frame,
        None,
        None,
        local_transforms,
    )
}

/// Apply [`ResolvedPoseLayer`]s onto `local_transforms`, selectively skipping rotation and/or
/// translation for any bone already injected in Stage 1 (`pre_expr_rot_mask` /
/// `pre_expr_trans_mask`) so missing DOFs and `local_scale` fall through cleanly in Stage 2
/// without double-applying already-written DOFs.
pub fn apply_resolved_pose_layers_to_transform_v_with_skip_mask(
    layers: &[ResolvedPoseLayer],
    pass: CrSkeletonPassOrder,
    skel_scale: f32,
    already_applied_additive_this_frame: bool,
    pre_expr_rot_mask: Option<&Stage1BoneMask>,
    pre_expr_trans_mask: Option<&Stage1BoneMask>,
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
        let canon_to_rest_obj =
            sanitize_canon_to_rest_obj_rot(Quat::from_array(layer.canon_to_rest_obj_rot));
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

            let skip_rot = pre_expr_rot_mask.is_some_and(|mask| bone_mask_contains(mask, idx));
            let skip_trans = pre_expr_trans_mask.is_some_and(|mask| bone_mask_contains(mask, idx));
            let cur = &mut local_transforms[idx];
            let mut touched = false;
            let parent_obj = Quat::from_xyzw(
                w_entry.parent_rest_obj_rot[0],
                w_entry.parent_rest_obj_rot[1],
                w_entry.parent_rest_obj_rot[2],
                w_entry.parent_rest_obj_rot[3],
            );

            if !skip_rot {
                if let Some(rot_in) = w_entry.local_rotation {
                    let rest_loc = Quat::from_xyzw(
                        w_entry.rest_local_rot[0],
                        w_entry.rest_local_rot[1],
                        w_entry.rest_local_rot[2],
                        w_entry.rest_local_rot[3],
                    );
                    if let Some(new_q) = retarget_local_rotation_with_align(
                        cur.rotation_quat(),
                        rest_loc,
                        parent_obj,
                        rot_in,
                        layer.mode,
                        layer.retarget,
                        effective_w,
                        canon_to_rest_obj,
                    ) {
                        cur.rotation = [new_q.x, new_q.y, new_q.z, new_q.w];
                        touched = true;
                    }
                }
            }

            if !skip_trans && w_entry.apply_translation {
                if let Some(pos_in) = w_entry.local_translation {
                    if let Some(new_p) = retarget_local_translation_with_align(
                        cur.translation_vec3(),
                        Vec3::from_array(w_entry.rest_local_pos),
                        parent_obj,
                        pos_in,
                        skel_scale,
                        layer.mode,
                        layer.retarget,
                        effective_w,
                        canon_to_rest_obj,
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
        bones[i].retarget_rest_local_rot = bones[i].default_rot;
        bones[i].retarget_parent_rest_obj_rot = bones[i].parent_rest_obj_rot;
        bones[i].retarget_obj_rot = bones[i].rest_obj_rot;
    }
}

/// Pre-resolved bone-index target for [`compute_live_tpose_retarget_frames`], derived from a
/// data-driven [`backlot_bridge::RetargetRigProfile`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedRetargetLimbTarget {
    pub bone_index: u16,
    pub child_index: u16,
    pub canonical_dir: [f32; 3],
    pub child_is_world_level: bool,
}

/// Compute hierarchical virtual T-pose retargeting frames (`retarget_rest_local_rot`,
/// `retarget_parent_rest_obj_rot`) across all composite sub-skeletons so canonical `0°` T-pose
/// `.bclip` deltas retarget cleanly onto A-pose / bent-limb rigs (RDR2, GTA VI, quadrupeds,
/// and custom humanoids).
///
/// Each [`ResolvedRetargetLimbTarget`] aligns `bone_index` via a minimal swing rotation
/// (guarded to `<= 85°`) so `child_index.default_pos` (when longer than `min_bone_len_m`)
/// points along `canon_to_rest_obj * canonical_dir`, propagating the straightened virtual
/// parent orientation top-down to all descendants (`Forearm`, `Hand`, `Foot`, fingers, attachments).
/// Terminal ground-contact bones marked `child_is_world_level: true` preserve their world-level
/// rest orientation instead of inheriting parent limb slant.
pub fn compute_live_tpose_retarget_frames(
    bones: &mut [LiveRestBone],
    attach_bone_per_sub_skel: &[(usize, usize, Option<u16>)],
    canon_to_rest_obj: Quat,
    limb_child_targets: &[ResolvedRetargetLimbTarget],
    min_bone_len_m: f32,
) {
    const MAX_SWING_ANGLE_RAD: f32 = 1.4835; // 85 deg safety guard against malformed/non-humanoid flips

    let min_len = if min_bone_len_m.is_finite() && min_bone_len_m > 0.0 {
        min_bone_len_m.max(1e-3)
    } else {
        1e-3
    };

    let n = bones.len();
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

    let mut targets: Vec<Option<(usize, Vec3)>> = vec![None; n];
    let mut level_end_bones = vec![false; n];
    for &target in limb_child_targets {
        let b = target.bone_index as usize;
        let c = target.child_index as usize;
        if b >= n || c >= n || composite_parent[c] != b as i32 {
            continue;
        }
        let child_pos = Vec3::from_array(bones[c].default_pos);
        let canon_dir = Vec3::from_array(target.canonical_dir);
        if !child_pos.is_finite()
            || child_pos.length() <= min_len
            || !canon_dir.is_finite()
            || canon_dir.length_squared() <= 1e-10
        {
            continue;
        }
        targets[b] = Some((c, canon_dir));
        if target.child_is_world_level {
            level_end_bones[c] = true;
        }
    }

    let q_align = sanitize_canon_to_rest_obj_rot(canon_to_rest_obj);
    let mut resolved = vec![false; n];
    let mut visiting = vec![false; n];
    let mut virt_obj_rot = vec![Quat::IDENTITY; n];
    let mut retarget_local = vec![[0.0f32, 0.0, 0.0, 1.0]; n];

    #[allow(clippy::too_many_arguments)]
    fn resolve_virt(
        idx: usize,
        bones: &[LiveRestBone],
        composite_parent: &[i32],
        targets: &[Option<(usize, Vec3)>],
        level_end_bones: &[bool],
        q_align: Quat,
        resolved: &mut [bool],
        visiting: &mut [bool],
        virt_obj_rot: &mut [Quat],
        retarget_local: &mut [[f32; 4]],
    ) -> Quat {
        if resolved[idx] {
            return virt_obj_rot[idx];
        }
        let raw_def = bones[idx].default_rot;
        let local_q = Quat::from_xyzw(raw_def[0], raw_def[1], raw_def[2], raw_def[3]);
        let local_q = if local_q.is_finite() && local_q.length_squared() > 1e-10 {
            local_q.normalize()
        } else {
            Quat::IDENTITY
        };
        if visiting[idx] {
            virt_obj_rot[idx] = local_q;
            retarget_local[idx] = raw_def;
            resolved[idx] = true;
            return local_q;
        }
        visiting[idx] = true;
        let parent_virt = if composite_parent[idx] >= 0 {
            resolve_virt(
                composite_parent[idx] as usize,
                bones,
                composite_parent,
                targets,
                level_end_bones,
                q_align,
                resolved,
                visiting,
                virt_obj_rot,
                retarget_local,
            )
        } else {
            Quat::IDENTITY
        };
        let curr_obj = (parent_virt * local_q).normalize();
        let mut out_local = raw_def;
        let mut out_virt = curr_obj;

        if level_end_bones[idx] {
            let rest_obj = Quat::from_array(bones[idx].rest_obj_rot);
            if rest_obj.is_finite() && rest_obj.length_squared() > 1e-10 {
                let rest_obj_n = rest_obj.normalize();
                let level_local = (parent_virt.conjugate() * rest_obj_n).normalize();
                if level_local.is_finite() {
                    out_local = level_local.to_array();
                    out_virt = rest_obj_n;
                }
            }
        } else if let Some((child_idx, canon_dir)) = targets[idx] {
            let child_pos = Vec3::from_array(bones[child_idx].default_pos);
            let d_curr = curr_obj.mul_vec3(child_pos).normalize_or_zero();
            let d_ref = q_align.mul_vec3(canon_dir).normalize_or_zero();
            if let Some(q_swing) = safe_from_rotation_arc(d_curr, d_ref) {
                let swing_angle = 2.0 * q_swing.w.clamp(-1.0, 1.0).acos();
                if swing_angle.is_finite() && swing_angle <= MAX_SWING_ANGLE_RAD {
                    let swung_obj = (q_swing * curr_obj).normalize();
                    let swung_local = (parent_virt.conjugate() * q_swing * curr_obj).normalize();
                    if swung_obj.is_finite() && swung_local.is_finite() {
                        out_local = swung_local.to_array();
                        out_virt = swung_obj;
                    }
                }
            }
        }

        virt_obj_rot[idx] = out_virt;
        retarget_local[idx] = out_local;
        resolved[idx] = true;
        visiting[idx] = false;
        out_virt
    }

    for i in 0..n {
        let _ = resolve_virt(
            i,
            bones,
            &composite_parent,
            &targets,
            &level_end_bones,
            q_align,
            &mut resolved,
            &mut visiting,
            &mut virt_obj_rot,
            &mut retarget_local,
        );
    }

    for i in 0..n {
        let parent_virt = if composite_parent[i] >= 0 {
            virt_obj_rot[composite_parent[i] as usize]
        } else {
            Quat::IDENTITY
        };
        bones[i].retarget_rest_local_rot = retarget_local[i];
        bones[i].retarget_parent_rest_obj_rot = parent_virt.to_array();
        bones[i].retarget_obj_rot = virt_obj_rot[i].to_array();
    }
}

/// Compute pose-invariant rest-pose object-space bone positions `[x, y, z]` across all composite
/// sub-skeletons directly from `crSkeletonData` (`default_rot` + `default_pos`) so
/// `SkeletonMetrics::from_rest_pose_positions` is completely immune to crouch/sit/emote poses.
pub fn compute_live_rest_object_positions(
    bones: &[LiveRestBone],
    attach_bone_per_sub_skel: &[(usize, usize, Option<u16>)],
) -> Vec<[f32; 3]> {
    let n = bones.len();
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

    let mut resolved = vec![false; n];
    let mut visiting = vec![false; n];
    let mut obj_pos = vec![Vec3::ZERO; n];
    let mut obj_rot = vec![Quat::IDENTITY; n];

    fn resolve_pos(
        idx: usize,
        bones: &[LiveRestBone],
        composite_parent: &[i32],
        resolved: &mut [bool],
        visiting: &mut [bool],
        obj_pos: &mut [Vec3],
        obj_rot: &mut [Quat],
    ) -> (Vec3, Quat) {
        if resolved[idx] {
            return (obj_pos[idx], obj_rot[idx]);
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
        let local_p = Vec3::from_array(bones[idx].default_pos);
        let local_p = if local_p.is_finite() {
            local_p
        } else {
            Vec3::ZERO
        };

        if visiting[idx] {
            obj_pos[idx] = local_p;
            obj_rot[idx] = local_q;
            resolved[idx] = true;
            return (local_p, local_q);
        }
        visiting[idx] = true;
        let (p_pos, p_rot) = if composite_parent[idx] >= 0 {
            resolve_pos(
                composite_parent[idx] as usize,
                bones,
                composite_parent,
                resolved,
                visiting,
                obj_pos,
                obj_rot,
            )
        } else {
            (Vec3::ZERO, Quat::IDENTITY)
        };
        let out_p = p_pos + p_rot.mul_vec3(local_p);
        let out_q = (p_rot * local_q).normalize();
        obj_pos[idx] = out_p;
        obj_rot[idx] = out_q;
        resolved[idx] = true;
        visiting[idx] = false;
        (out_p, out_q)
    }

    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (p, _) = resolve_pos(
            i,
            bones,
            &composite_parent,
            &mut resolved,
            &mut visiting,
            &mut obj_pos,
            &mut obj_rot,
        );
        out.push(p.to_array());
    }
    out
}

/// Pre-resolved bone indices and physics-calibrated anisotropic elliptical torso parameters
/// for zero-allocation real-time arm-vs-torso/coat/gunbelt self-collision pushout inside
/// `crFrame::FastPoseAndUpdate`.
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
    /// Lateral torso half-width at the chest (`0.5 * max(chest_width_mm, waist_width_mm) / 1000.0`).
    pub torso_half_width_m: f32,
    /// Lateral torso half-width at the waist/pelvis (`0.5 * waist_width_mm / 1000.0`); when `> 0`,
    /// the torso ellipsoid tapers anatomically from waist at `torso_bot` to chest at `chest_pos`.
    pub waist_half_width_m: f32,
    /// Anterior (front) torso depth from spine centerline (`max(chest_anterior_mm, belly_anterior_mm) / 1000.0`).
    pub torso_depth_front_m: f32,
    /// Posterior (back) torso depth from spine centerline (`max(chest_posterior_mm, belly_posterior_mm) / 1000.0`).
    pub torso_depth_back_m: f32,
    /// Lower pelvis/hip extension below `pelvis_idx` along `-up_axis` (`max(pelvis_anterior_mm, pelvis_posterior_mm) / 1000.0`).
    pub torso_pelvis_ext_m: f32,
    /// Forearm/hand cross-sectional radius (`effective_arm_radius_mm() / 1000.0`).
    pub arm_radius_m: f32,
    /// Smooth outer $C^1$ cushion margin (`0.5 * arm_radius_m`).
    pub soft_margin_m: f32,
    /// Smooth blend weight (`0.0..=1.0`) matching the active pose layer so blend-in never snaps.
    pub blend_weight: f32,
    /// Bitmask of arms currently owned by active IK/6-DoF effectors (`bit 0 = left`, `bit 1 = right`)
    /// so self-collision pushout never fights intentional handheld/corridor reaches.
    pub skip_arms_mask: u8,
}

impl SelfCollisionArmIndices {
    /// Construct an enabled anisotropic elliptical self-collision spec directly from
    /// pose-invariant / ragdoll-calibrated [`SkeletonMetrics`] with zero magic multipliers.
    #[allow(clippy::too_many_arguments)]
    pub fn from_skeleton_metrics(
        root_idx: u16,
        pelvis_idx: u16,
        chest_idx: u16,
        l_shoulder_parent_idx: i16,
        l_upper_arm_idx: u16,
        l_forearm_idx: u16,
        l_hand_idx: u16,
        r_shoulder_parent_idx: i16,
        r_upper_arm_idx: u16,
        r_forearm_idx: u16,
        r_hand_idx: u16,
        metrics: &SkeletonMetrics,
    ) -> Self {
        let torso_half_width_m =
            0.5 * (f32::from(metrics.chest_width_mm.max(metrics.waist_width_mm)) / 1000.0);
        let waist_half_width_m = 0.5 * (f32::from(metrics.waist_width_mm) / 1000.0);
        let torso_depth_front_m =
            f32::from(metrics.chest_anterior_mm.max(metrics.belly_anterior_mm)) / 1000.0;
        let torso_depth_back_m =
            f32::from(metrics.chest_posterior_mm.max(metrics.belly_posterior_mm)) / 1000.0;
        let torso_pelvis_ext_m =
            f32::from(metrics.pelvis_anterior_mm.max(metrics.pelvis_posterior_mm)) / 1000.0;
        let arm_radius_m = f32::from(metrics.effective_arm_radius_mm()) / 1000.0;
        let soft_margin_m = 0.5 * arm_radius_m;
        Self {
            enabled: true,
            root_idx,
            pelvis_idx,
            chest_idx,
            l_shoulder_parent_idx,
            l_upper_arm_idx,
            l_forearm_idx,
            l_hand_idx,
            r_shoulder_parent_idx,
            r_upper_arm_idx,
            r_forearm_idx,
            r_hand_idx,
            torso_half_width_m,
            waist_half_width_m,
            torso_depth_front_m,
            torso_depth_back_m,
            torso_pelvis_ext_m,
            arm_radius_m,
            soft_margin_m,
            blend_weight: 0.0,
            skip_arms_mask: 0,
        }
    }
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

/// Push a single arm (`shoulder -> elbow -> hand`) cleanly outside the actor's anisotropic
/// elliptical torso/coat/gunbelt capsule (`torso_bot -> chest_pos`) by applying a minimal swing
/// rotation to `local_transforms[upper_idx]`.
#[allow(clippy::too_many_arguments)]
fn push_arm_outside_torso_capsule(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    torso_bot: Vec3,
    chest_pos: Vec3,
    right_axis: Vec3,
    forward_axis: Vec3,
    up_axis: Vec3,
    spec: &SelfCollisionArmIndices,
    shoulder_parent_idx: i16,
    upper_idx: usize,
    forearm_idx: usize,
    hand_idx: usize,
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

    let arm_r = if spec.arm_radius_m.is_finite() && spec.arm_radius_m > 0.0 {
        spec.arm_radius_m
    } else {
        0.0
    };
    let half_width = if spec.torso_half_width_m.is_finite() && spec.torso_half_width_m > 0.0 {
        spec.torso_half_width_m
    } else {
        0.0
    };
    let depth_front = if spec.torso_depth_front_m.is_finite() && spec.torso_depth_front_m > 0.0 {
        spec.torso_depth_front_m
    } else {
        0.0
    };
    let depth_back = if spec.torso_depth_back_m.is_finite() && spec.torso_depth_back_m > 0.0 {
        spec.torso_depth_back_m
    } else {
        0.0
    };
    let soft_margin = if spec.soft_margin_m.is_finite() && spec.soft_margin_m > 0.0 {
        spec.soft_margin_m
    } else {
        0.0
    };

    // Up to 3 lightweight spherical-arc iterations (~60 ns) against the anisotropic elliptical
    // torso cross-section with a C1-smooth soft cushion so arms glide cleanly around the torso.
    let mut total_delta_obj = Quat::IDENTITY;
    let mut any_push = false;
    let mut el_pos = el_orig;
    let mut hn_pos = hn_orig;

    for _ in 0..3 {
        // Test only the forearm-to-hand segment against the torso capsule: the upper arm attaches
        // directly to the shoulder socket, so testing mid-upper-arm against the torso capsule
        // causes false shoulder pushouts and jitter on clear hanging arms.
        let (p_torso, p_arm) = closest_points_segments(torso_bot, chest_pos, el_pos, hn_pos);
        let diff = p_arm - p_torso;
        let dx = diff.dot(right_axis);
        let dy = diff.dot(forward_axis);
        let dz = diff.dot(up_axis);

        let torso_len = (chest_pos - torso_bot).length();
        let s_torso = if torso_len > 1e-4 {
            ((p_torso - torso_bot).dot(up_axis) / torso_len).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let waist_hw = if spec.waist_half_width_m.is_finite() && spec.waist_half_width_m > 0.0 {
            spec.waist_half_width_m.min(half_width)
        } else {
            half_width
        };
        let tapered_hw = waist_hw + (half_width - waist_hw) * s_torso;

        let rx = (tapered_hw + arm_r).max(0.05);
        let ry = ((if dy >= 0.0 { depth_front } else { depth_back }) + arm_r).max(0.05);
        let rz = rx.min(ry);

        let radial = dx.hypot(dy).hypot(dz);
        let u = (dx / rx).hypot(dy / ry).hypot(dz / rz);

        let (escape_dir, pen) = if u <= 1e-6 {
            let dir = outward_fallback_dir.normalize_or_zero();
            (dir, rz + 0.5 * soft_margin)
        } else {
            let r_surf = radial / u;
            let signed_clearance = radial - r_surf;
            if signed_clearance >= soft_margin {
                break;
            }
            let pen = if signed_clearance >= 0.0 {
                let t = (soft_margin - signed_clearance) / soft_margin;
                0.5 * soft_margin * t * t
            } else {
                (-signed_clearance) + 0.5 * soft_margin
            };
            let grad_x = dx / (rx * rx);
            let grad_y = dy / (ry * ry);
            let grad = right_axis * grad_x + forward_axis * grad_y;
            let dir = if grad.length_squared() > 1e-10 {
                grad.normalize()
            } else {
                outward_fallback_dir.normalize_or_zero()
            };
            (dir, pen)
        };

        if escape_dir.length_squared() <= 1e-6 || !pen.is_finite() || pen <= 1e-4 {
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

/// Real-time anisotropic elliptical arm-vs-torso/coat/gunbelt self-collision solver running directly
/// on live `RageTransformV` local/object buffers with zero allocations.
///
/// Derives the torso's live orthonormal `(right_axis, forward_axis, up_axis)` frame directly from
/// `object_transforms` (`pelvis`, `chest`, `L_UpperArm`, `R_UpperArm`) so it works identically in
/// both RAGE (`+Y` forward) and Backlot canonical (`-Y` forward) spaces as well as leaning/prone poses.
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
    if !spec.blend_weight.is_finite() || spec.blend_weight <= 0.0 {
        return 0;
    }
    let blend_weight = spec.blend_weight.clamp(0.0, 1.0);

    // Derive the torso's live orthonormal `(right_axis, forward_axis, up_axis)` frame directly
    // from live object-space spine and shoulder positions (exact in both RAGE and Canonical spaces).
    let up_axis = (chest_pos - pelvis_pos).normalize_or(Vec3::Z);
    let sh_span = if (spec.l_upper_arm_idx as usize) < object_transforms.len()
        && (spec.r_upper_arm_idx as usize) < object_transforms.len()
    {
        let l_sh = object_transforms[spec.l_upper_arm_idx as usize].translation_vec3();
        let r_sh = object_transforms[spec.r_upper_arm_idx as usize].translation_vec3();
        if l_sh.is_finite() && r_sh.is_finite() {
            r_sh - l_sh
        } else {
            Vec3::X
        }
    } else {
        Vec3::X
    };
    let right_proj = sh_span - up_axis * sh_span.dot(up_axis);
    let right_axis = if right_proj.is_finite() && right_proj.length_squared() > 1e-6 {
        right_proj.normalize()
    } else {
        let ref_axis = if up_axis.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
        (ref_axis - up_axis * ref_axis.dot(up_axis)).normalize_or(Vec3::X)
    };
    let forward_axis = up_axis.cross(right_axis).normalize_or(Vec3::Y);

    let pelvis_ext = if spec.torso_pelvis_ext_m.is_finite() && spec.torso_pelvis_ext_m > 0.0 {
        spec.torso_pelvis_ext_m
    } else {
        0.0
    };
    let torso_bot = pelvis_pos - up_axis * pelvis_ext;

    let left_fallback = (-right_axis + forward_axis * 0.25).normalize_or(-right_axis);
    let right_fallback = (right_axis + forward_axis * 0.25).normalize_or(right_axis);

    let mut pushed = 0usize;
    if (spec.skip_arms_mask & 1) == 0
        && push_arm_outside_torso_capsule(
            local_transforms,
            object_transforms,
            torso_bot,
            chest_pos,
            right_axis,
            forward_axis,
            up_axis,
            spec,
            spec.l_shoulder_parent_idx,
            spec.l_upper_arm_idx as usize,
            spec.l_forearm_idx as usize,
            spec.l_hand_idx as usize,
            left_fallback,
            blend_weight,
        )
    {
        pushed += 1;
    }
    if (spec.skip_arms_mask & 2) == 0
        && push_arm_outside_torso_capsule(
            local_transforms,
            object_transforms,
            torso_bot,
            chest_pos,
            right_axis,
            forward_axis,
            up_axis,
            spec,
            spec.r_shoulder_parent_idx,
            spec.r_upper_arm_idx as usize,
            spec.r_forearm_idx as usize,
            spec.r_hand_idx as usize,
            right_fallback,
            blend_weight,
        )
    {
        pushed += 1;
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

/// Pre-resolved live Stage-2 analytic 2-bone IK pin queued into the lock-free SPMC snapshot ring
/// so worker-thread `crFrame::FastPoseAndUpdate` / `crSkeleton::Update` performs zero allocations,
/// zero locks, and zero `crSkeletonData` pointer chasing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveTwoBoneIkPin {
    pub upper_parent_idx: i16,
    pub upper_idx: u16,
    pub mid_idx: u16,
    pub end_idx: u16,
    pub target_world: [f32; 3],
    pub pole_world: [f32; 3],
    pub weight: f32,
    pub keep_end_level: bool,
}

/// Pre-resolved live Stage-2 6-DoF limb effector queued into the lock-free SPMC snapshot ring
/// so worker-thread `crFrame::FastPoseAndUpdate` / `crSkeleton::Update` tracks world-space
/// socket targets (including non-zero tool/bottle `source_offset_local` and canonical world
/// orientation) with zero allocations, zero locks, and zero `crSkeletonData` pointer chasing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveSixDofEffector {
    pub upper_parent_idx: i16,
    pub upper_idx: u16,
    pub mid_idx: u16,
    pub end_idx: u16,
    /// Socket offset in canonical `end_idx` local space (e.g. `[-0.14, 0, 0]` for held bottle tip).
    pub source_offset_local: [f32; 3],
    /// Socket rotation in canonical `end_idx` local space.
    pub source_rot_local: [f32; 4],
    /// Desired world-space position of the socket tip.
    pub target_world: [f32; 3],
    /// Optional desired world-space canonical orientation of the socket.
    pub target_rot_canon_world: Option<[f32; 4]>,
    /// Pre-aligned live `end_idx` bijective rest frame
    /// (`rest_root_to_live_root * LiveRestBone::retarget_obj_rot`).
    pub end_live_rest_obj_rot: [f32; 4],
    pub position_weight: f32,
    pub orientation_weight: f32,
    pub is_leg: bool,
    /// Optional clavicle bone (composite index, `-1` disables) upstream of `upper_idx`; must be
    /// `upper_parent_idx` or one of its ancestors. Absorbs out-of-reach deficits first.
    pub clavicle_idx: i16,
    /// Optional chest (`SKEL_Spine3`) bone (composite index, `-1` disables) upstream of
    /// `clavicle_idx`. Applied at most once per solve call (shared by both arms).
    pub spine3_idx: i16,
    /// Fraction `[0, 1]` of the out-of-comfort-reach deficit (`> 0.94 * (L1 + L2)`) absorbed
    /// upstream by clavicle (`<= 25 deg`) then spine3 (`<= 12 deg`). `0` disables reach sharing.
    pub spine_reach_share: f32,
    /// Neutral elbow/knee local rotation (mid relative to upper) in the virtual T-pose frame
    /// (`LiveRestBone::retarget_rest_local_rot` of `mid_idx`) used as the forearm twist reference.
    pub mid_neutral_local_rot: [f32; 4],
    /// Neutral wrist local rotation (end relative to mid) in the virtual T-pose frame
    /// (`LiveRestBone::retarget_rest_local_rot` of `end_idx`) used as the wrist clamp reference.
    pub end_neutral_local_rot: [f32; 4],
    /// Last solved elbow swivel (radians) persisted across ticks per `(actor, limb)` for smooth
    /// temporal continuity (`0.0` initially).
    pub prev_swivel_hint_rad: f32,
    /// Ergonomic wrist deviation clamp from `end_neutral_local_rot` in degrees (`<= 0` disables).
    pub max_wrist_deviation_deg: f32,
    /// Ergonomic minimum elbow/knee interior angle in degrees (`<= 0` disables).
    pub min_elbow_interior_deg: f32,
    /// Unit axis in canonical `end_idx` local space pointing from the end joint toward the
    /// digits (`+X` left hand, `-X` right hand). When set and an orientation target is active,
    /// the elbow swivels about the shoulder-to-wrist line to keep the forearm within
    /// [`SIX_DOF_WRIST_RELIEF_COMFORT_SWING_DEG`] of this axis. Zero disables wrist relief.
    pub end_distal_axis_local: [f32; 3],
    /// Orientation alignment mode matching `EffectorAlignMode::as_u8()`:
    /// `0 = PositionOnly`, `1 = AlignNormal` (swing-only matching canonical `+Y`), `2 = Full6DoF`.
    pub align_mode: u8,
    /// Optional mid-forearm roll helper bone (`RB_L_ForeArmRoll` / `RB_R_ForeArmRoll`, composite
    /// index, `-1` disables). When present, axial pronation/supination is driven on this twist
    /// helper while the elbow hinge (`mid_idx`) stays twist-bounded (`<= 20 deg`).
    pub forearm_roll_idx: i16,
}

impl Default for LiveSixDofEffector {
    fn default() -> Self {
        Self {
            upper_parent_idx: -1,
            upper_idx: 0,
            mid_idx: 0,
            end_idx: 0,
            source_offset_local: [0.0; 3],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: [0.0; 3],
            target_rot_canon_world: None,
            end_live_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            position_weight: 0.0,
            orientation_weight: 0.0,
            is_leg: false,
            clavicle_idx: -1,
            spine3_idx: -1,
            spine_reach_share: 0.0,
            mid_neutral_local_rot: [0.0, 0.0, 0.0, 1.0],
            end_neutral_local_rot: [0.0, 0.0, 0.0, 1.0],
            prev_swivel_hint_rad: 0.0,
            max_wrist_deviation_deg: 0.0,
            min_elbow_interior_deg: 0.0,
            end_distal_axis_local: [0.0; 3],
            align_mode: 2,
            forearm_roll_idx: -1,
        }
    }
}

/// Pre-resolved live Stage-2 6-DoF axial effector (`SKEL_Head`, `SKEL_Pelvis`, `SKEL_Spine0..3`)
/// queued into the lock-free SPMC snapshot ring so non-limb contact effectors reach the live rig
/// with zero allocations and zero locks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiveAxialEffector {
    pub parent_idx: i16,
    pub bone_idx: u16,
    pub is_pelvis: bool,
    /// `0 = PositionOnly`, `1 = AlignNormal`, `2 = Full6DoF`.
    pub align_mode: u8,
    pub source_offset_local: [f32; 3],
    pub source_rot_local: [f32; 4],
    pub target_world: [f32; 3],
    pub target_rot_canon_world: Option<[f32; 4]>,
    pub live_rest_obj_rot: [f32; 4],
    pub position_weight: f32,
    pub orientation_weight: f32,
}

impl Default for LiveAxialEffector {
    fn default() -> Self {
        Self {
            parent_idx: -1,
            bone_idx: 0,
            is_pelvis: false,
            align_mode: 2,
            source_offset_local: [0.0; 3],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: [0.0; 3],
            target_rot_canon_world: None,
            live_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            position_weight: 0.0,
            orientation_weight: 0.0,
        }
    }
}

/// Zero-allocation `Copy` snapshot payload for Stage-2 live 2-bone IK pins, 6-DoF effectors, and
/// pelvis offset:
/// `(live_ik_pins, live_six_dof_effectors, live_pelvis_offset_world, pelvis_bone_idx, pelvis_parent_idx)`.
pub type LiveIkPelvisSnapshot = (
    [Option<LiveTwoBoneIkPin>; 4],
    [Option<LiveSixDofEffector>; 4],
    Option<([f32; 3], f32)>,
    u16,
    i16,
);

#[inline]
fn rage_mat34v_is_valid(pm: &RageMat34V) -> bool {
    let r = Vec3::new(pm.right[0], pm.right[1], pm.right[2]);
    let f = Vec3::new(pm.forward[0], pm.forward[1], pm.forward[2]);
    let u = Vec3::new(pm.up[0], pm.up[1], pm.up[2]);
    let pos = Vec3::new(pm.pos[0], pm.pos[1], pm.pos[2]);
    r.is_finite()
        && f.is_finite()
        && u.is_finite()
        && pos.is_finite()
        && r.length_squared() > 1e-8
        && f.length_squared() > 1e-8
        && u.length_squared() > 1e-8
}

/// Transform a world-space point `p_world` into entity object space using the orthogonal inverse
/// of `[pm.right, pm.forward, pm.up]` and origin `pm.pos` (safely handling non-unit scale via
/// squared axis length).
#[inline]
pub fn world_to_entity_object(pm: &RageMat34V, p_world: Vec3) -> Vec3 {
    let r = Vec3::new(pm.right[0], pm.right[1], pm.right[2]);
    let f = Vec3::new(pm.forward[0], pm.forward[1], pm.forward[2]);
    let u = Vec3::new(pm.up[0], pm.up[1], pm.up[2]);
    let pos = Vec3::new(pm.pos[0], pm.pos[1], pm.pos[2]);
    let d = p_world - pos;
    let r_sq = r.length_squared();
    let f_sq = f.length_squared();
    let u_sq = u.length_squared();
    let rx = if r_sq > 1e-8 { d.dot(r) / r_sq } else { 0.0 };
    let fy = if f_sq > 1e-8 { d.dot(f) / f_sq } else { 0.0 };
    let uz = if u_sq > 1e-8 { d.dot(u) / u_sq } else { 0.0 };
    Vec3::new(rx, fy, uz)
}

#[inline]
fn world_delta_to_entity_object(pm: &RageMat34V, delta_world: Vec3) -> Vec3 {
    let r = Vec3::new(pm.right[0], pm.right[1], pm.right[2]);
    let f = Vec3::new(pm.forward[0], pm.forward[1], pm.forward[2]);
    let u = Vec3::new(pm.up[0], pm.up[1], pm.up[2]);
    let r_sq = r.length_squared();
    let f_sq = f.length_squared();
    let u_sq = u.length_squared();
    let rx = if r_sq > 1e-8 {
        delta_world.dot(r) / r_sq
    } else {
        0.0
    };
    let fy = if f_sq > 1e-8 {
        delta_world.dot(f) / f_sq
    } else {
        0.0
    };
    let uz = if u_sq > 1e-8 {
        delta_world.dot(u) / u_sq
    } else {
        0.0
    };
    Vec3::new(rx, fy, uz)
}

/// $C^1$-smooth `tanh` soft-stretch distance mapping across `0.94..0.992 * (L1 + L2)` matching
/// `backlot_stage::ik::soft_stretch_ik_reach` so knees/elbows never snap on full extension.
///
/// Public only so `backlot-runtime` can test it against the stage's copy
/// (`tests/ik_soft_stretch_parity.rs`); the two crates may not depend on each other.
#[doc(hidden)]
#[inline]
pub fn soft_stretch_ik_reach(raw_dist: f32, upper_len: f32, lower_len: f32) -> f32 {
    let total_len = (upper_len + lower_len).max(1e-4);
    let soft_start = (total_len * 0.94).max(1e-4);
    let max_reach = (total_len * 0.992).max(soft_start + 1e-5);
    let soft_span = (max_reach - soft_start).max(1e-5);
    let diff_reach = (upper_len - lower_len).abs();
    let min_reach = diff_reach
        .max(0.02_f32.min(max_reach * 0.99))
        .min(max_reach);

    if raw_dist <= min_reach {
        min_reach
    } else if raw_dist <= soft_start {
        raw_dist
    } else {
        let u = ((raw_dist - soft_start) / soft_span).max(0.0);
        (soft_start + soft_span * u.tanh()).clamp(min_reach, max_reach)
    }
}

/// Shortest-arc quaternion mapping `from` to `to` with full finiteness, zero-length, and
/// anti-parallel guards (`w >= 0` guaranteed for smooth `Quat::IDENTITY.slerp`).
#[inline]
fn safe_from_rotation_arc(from: Vec3, to: Vec3) -> Option<Quat> {
    if !from.is_finite() || !to.is_finite() {
        return None;
    }
    let f_sq = from.length_squared();
    let t_sq = to.length_squared();
    if f_sq <= 1e-10 || t_sq <= 1e-10 {
        return None;
    }
    let fn_v = from / f_sq.sqrt();
    let tn_v = to / t_sq.sqrt();
    let dot = fn_v.dot(tn_v);
    let q = if dot >= 0.999_999 {
        Quat::IDENTITY
    } else if dot <= -0.999_999 {
        let fallback = if fn_v.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
        let axis = fn_v.cross(fallback);
        let axis_len = axis.length();
        if !axis_len.is_finite() || axis_len <= 1e-6 {
            return None;
        }
        Quat::from_axis_angle(axis / axis_len, core::f32::consts::PI)
    } else {
        Quat::from_rotation_arc(fn_v, tn_v)
    };
    if q.is_finite() && q.length_squared() > 1e-10 {
        let mut qn = q.normalize();
        if qn.w < 0.0 {
            qn = -qn;
        }
        Some(qn)
    } else {
        None
    }
}

/// Zero-allocation Stage-2 pelvis offset pass directly on a live `RageTransformV` skeleton.
///
/// Converts `delta_world * weight` into entity object space, clamps to
/// [`MAX_SAFE_BONE_TRANSLATION_DELTA_M`], transforms into `pelvis_idx`'s parent-local space, and
/// adds the delta onto `local_transforms[pelvis_idx].translation`.
///
/// Callers with an FK rebuilder (`crSkeleton::Update`) should rebuild `object_transforms` before
/// running [`apply_live_two_bone_ik_pins`] so hip origins reflect the shifted pelvis.
fn apply_live_pelvis_offset_inner(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    pelvis_idx: u16,
    pelvis_parent_idx: i16,
    pelvis_offset_world: Option<([f32; 3], f32)>,
) -> Option<Vec3> {
    let (delta_arr, weight) = pelvis_offset_world?;
    if !weight.is_finite() || weight <= 1e-4 || !rage_mat34v_is_valid(parent_matrix) {
        return None;
    }
    let idx = pelvis_idx as usize;
    if idx >= local_transforms.len() {
        return None;
    }
    let delta_world = Vec3::from_array(delta_arr);
    if !delta_world.is_finite() {
        return None;
    }
    let w = weight.clamp(0.0, 1.0);
    let scaled_world = delta_world * w;
    if !scaled_world.is_finite() || scaled_world.length_squared() <= 1e-10 {
        return None;
    }

    let mut obj_delta = world_delta_to_entity_object(parent_matrix, scaled_world);
    let len = obj_delta.length();
    if !obj_delta.is_finite() || !len.is_finite() || len <= 1e-6 {
        return None;
    }
    if len > MAX_SAFE_BONE_TRANSLATION_DELTA_M {
        obj_delta *= MAX_SAFE_BONE_TRANSLATION_DELTA_M / len;
    }

    let local_delta = if pelvis_parent_idx >= 0
        && (pelvis_parent_idx as usize) < object_transforms.len()
    {
        let p_tf = &object_transforms[pelvis_parent_idx as usize];
        let unscaled = p_tf.rotation_quat().conjugate().mul_vec3(obj_delta);
        let ps = p_tf.scale_vec3();
        let inv_s = Vec3::new(
            if ps.x.is_finite() && ps.x.abs() > 0.1 && ps.x.abs() < 10.0 {
                1.0 / ps.x
            } else {
                1.0
            },
            if ps.y.is_finite() && ps.y.abs() > 0.1 && ps.y.abs() < 10.0 {
                1.0 / ps.y
            } else {
                1.0
            },
            if ps.z.is_finite() && ps.z.abs() > 0.1 && ps.z.abs() < 10.0 {
                1.0 / ps.z
            } else {
                1.0
            },
        );
        unscaled * inv_s
    } else {
        obj_delta
    };

    let cur_t = local_transforms[idx].translation_vec3();
    if !local_delta.is_finite() || !cur_t.is_finite() {
        return None;
    }
    let next_t = cur_t + local_delta;
    if !next_t.is_finite() {
        return None;
    }
    local_transforms[idx].translation[0] = next_t.x;
    local_transforms[idx].translation[1] = next_t.y;
    local_transforms[idx].translation[2] = next_t.z;
    Some(obj_delta)
}

pub fn apply_live_pelvis_offset(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    pelvis_idx: u16,
    pelvis_parent_idx: i16,
    pelvis_offset_world: Option<([f32; 3], f32)>,
) -> bool {
    apply_live_pelvis_offset_inner(
        local_transforms,
        object_transforms,
        parent_matrix,
        pelvis_idx,
        pelvis_parent_idx,
        pelvis_offset_world,
    )
    .is_some()
}

/// Zero-allocation Stage-2 analytic 2-bone IK solver directly on a live `RageTransformV` skeleton.
///
/// For each active pin (`weight > 1e-4`), transforms `target_world` and `pole_world` into entity
/// object space, applies the $C^1$ `tanh` soft-stretch damper across `0.94..0.992 * (L1 + L2)`,
/// solves the exact law-of-cosines triangle in the `(upper -> target, pole)` plane, writes
/// minimal parent-conjugated swing deltas to `upper_idx` and `mid_idx`, and when
/// `pin.keep_end_level` is `true`, counter-rotates `end_idx` so boots stay flat on the ground.
///
/// Returns the number of pins solved (`0..=4`).
pub fn apply_live_two_bone_ik_pins(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    pins: &[Option<LiveTwoBoneIkPin>; 4],
) -> usize {
    apply_live_two_bone_ik_pins_with_pelvis_delta(
        local_transforms,
        object_transforms,
        parent_matrix,
        pins,
        Vec3::ZERO,
    )
}

fn apply_live_two_bone_ik_pins_with_pelvis_delta(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    pins: &[Option<LiveTwoBoneIkPin>; 4],
    pelvis_delta_obj: Vec3,
) -> usize {
    if !rage_mat34v_is_valid(parent_matrix) {
        return 0;
    }
    let mut solved = 0usize;
    for pin_opt in pins {
        let Some(pin) = pin_opt else {
            continue;
        };
        if !pin.weight.is_finite() || pin.weight <= 1e-4 {
            continue;
        }
        let upper_idx = pin.upper_idx as usize;
        let mid_idx = pin.mid_idx as usize;
        let end_idx = pin.end_idx as usize;
        if upper_idx >= local_transforms.len()
            || mid_idx >= local_transforms.len()
            || end_idx >= local_transforms.len()
            || upper_idx >= object_transforms.len()
            || mid_idx >= object_transforms.len()
            || end_idx >= object_transforms.len()
            || upper_idx == mid_idx
            || mid_idx == end_idx
            || upper_idx == end_idx
        {
            continue;
        }

        let target_world = Vec3::from_array(pin.target_world);
        let pole_world = Vec3::from_array(pin.pole_world);
        if !target_world.is_finite() || !pole_world.is_finite() {
            continue;
        }

        let target_obj = world_to_entity_object(parent_matrix, target_world);
        let pole_obj = world_to_entity_object(parent_matrix, pole_world);
        let upper_pos = object_transforms[upper_idx].translation_vec3() + pelvis_delta_obj;
        let mid_pos = object_transforms[mid_idx].translation_vec3() + pelvis_delta_obj;
        let end_pos = object_transforms[end_idx].translation_vec3() + pelvis_delta_obj;
        if !target_obj.is_finite()
            || !pole_obj.is_finite()
            || !upper_pos.is_finite()
            || !mid_pos.is_finite()
            || !end_pos.is_finite()
        {
            continue;
        }

        let v_upper_orig = mid_pos - upper_pos;
        let v_lower_orig = end_pos - mid_pos;
        let l1 = v_upper_orig.length();
        let l2 = v_lower_orig.length();
        if !l1.is_finite() || !l2.is_finite() || l1 <= 0.05 || l2 <= 0.05 {
            continue;
        }

        let to_target = target_obj - upper_pos;
        let raw_dist = to_target.length();
        if !to_target.is_finite() || !raw_dist.is_finite() {
            continue;
        }

        let clamped_dist = soft_stretch_ik_reach(raw_dist, l1, l2);
        let dir = if raw_dist > 1e-5 {
            to_target / raw_dist
        } else {
            Vec3::NEG_Z
        };

        // Orthonormal bend axis in the `(upper -> target, pole)` plane with safe fallback if
        // `pole_obj` is collinear with `upper -> target`.
        let to_pole = pole_obj - upper_pos;
        let proj = if to_pole.is_finite() {
            to_pole - dir * to_pole.dot(dir)
        } else {
            Vec3::ZERO
        };
        let proj_sq = proj.length_squared();
        let bend_axis = if proj_sq.is_finite() && proj_sq > 1e-6 {
            proj / proj_sq.sqrt()
        } else {
            let cur_bend = v_upper_orig - dir * v_upper_orig.dot(dir);
            let cur_sq = cur_bend.length_squared();
            if cur_sq.is_finite() && cur_sq > 1e-6 {
                cur_bend / cur_sq.sqrt()
            } else {
                let fallback = if dir.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
                let cross = dir.cross(fallback);
                let cross_len = cross.length();
                if cross_len.is_finite() && cross_len > 1e-6 {
                    cross / cross_len
                } else {
                    Vec3::X
                }
            }
        };

        let denom_alpha = 2.0 * l1 * clamped_dist;
        if !denom_alpha.is_finite() || denom_alpha <= 1e-6 {
            continue;
        }
        let cos_alpha_raw = (l1 * l1 + clamped_dist * clamped_dist - l2 * l2) / denom_alpha;
        if !cos_alpha_raw.is_finite() {
            continue;
        }
        let cos_alpha = cos_alpha_raw.clamp(-1.0, 1.0);
        let sin_alpha = (1.0 - cos_alpha * cos_alpha).max(0.0).sqrt();

        let new_mid_pos = upper_pos + dir * (l1 * cos_alpha) + bend_axis * (l1 * sin_alpha);
        let new_end_pos = upper_pos + dir * clamped_dist;
        if !new_mid_pos.is_finite() || !new_end_pos.is_finite() {
            continue;
        }

        let Some(q_upper_obj) = safe_from_rotation_arc(v_upper_orig, new_mid_pos - upper_pos)
        else {
            continue;
        };
        let w = pin.weight.clamp(0.0, 1.0);
        let q_upper_obj_w = Quat::IDENTITY.slerp(q_upper_obj, w).normalize();
        if !q_upper_obj_w.is_finite() {
            continue;
        }

        let upper_parent_obj = if pin.upper_parent_idx >= 0
            && (pin.upper_parent_idx as usize) < object_transforms.len()
        {
            object_transforms[pin.upper_parent_idx as usize].rotation_quat()
        } else {
            Quat::IDENTITY
        };
        let upper_local_delta =
            (upper_parent_obj.conjugate() * q_upper_obj_w * upper_parent_obj).normalize();
        let next_upper_local =
            (upper_local_delta * local_transforms[upper_idx].rotation_quat()).normalize();
        if !next_upper_local.is_finite() {
            continue;
        }

        let v_lower_after_upper = q_upper_obj_w.mul_vec3(v_lower_orig);
        let v_lower_target = new_end_pos - new_mid_pos;
        let Some(q_mid_obj) = safe_from_rotation_arc(v_lower_after_upper, v_lower_target) else {
            continue;
        };
        let q_mid_obj_w = Quat::IDENTITY.slerp(q_mid_obj, w).normalize();
        if !q_mid_obj_w.is_finite() {
            continue;
        }

        let upper_obj_updated =
            (q_upper_obj_w * object_transforms[upper_idx].rotation_quat()).normalize();
        let mid_local_delta =
            (upper_obj_updated.conjugate() * q_mid_obj_w * upper_obj_updated).normalize();
        let next_mid_local =
            (mid_local_delta * local_transforms[mid_idx].rotation_quat()).normalize();
        if !next_mid_local.is_finite() {
            continue;
        }

        let next_end_local_opt = if pin.keep_end_level {
            let q_total = (q_mid_obj_w * q_upper_obj_w).normalize();
            let mid_obj_updated =
                (q_total * object_transforms[mid_idx].rotation_quat()).normalize();
            let end_local_delta =
                (mid_obj_updated.conjugate() * q_total.conjugate() * mid_obj_updated).normalize();
            let next_end =
                (end_local_delta * local_transforms[end_idx].rotation_quat()).normalize();
            if next_end.is_finite() {
                Some(next_end)
            } else {
                None
            }
        } else {
            None
        };

        local_transforms[upper_idx].rotation = [
            next_upper_local.x,
            next_upper_local.y,
            next_upper_local.z,
            next_upper_local.w,
        ];
        local_transforms[mid_idx].rotation = [
            next_mid_local.x,
            next_mid_local.y,
            next_mid_local.z,
            next_mid_local.w,
        ];
        if let Some(next_end_local) = next_end_local_opt {
            local_transforms[end_idx].rotation = [
                next_end_local.x,
                next_end_local.y,
                next_end_local.z,
                next_end_local.w,
            ];
        }
        solved += 1;
    }
    solved
}

/// Global telemetry: total number of 6-DoF solves where wrist flexion/pronation hit an ergonomic clamp.
pub static SIX_DOF_WRIST_CLAMPED_TOTAL: AtomicU64 = AtomicU64::new(0);
/// Global telemetry: latest observed max elbow hinge axial twist (millidegrees) across solved arms.
pub static MAX_ELBOW_TWIST_MILLIDEG: AtomicU32 = AtomicU32::new(0);

/// Maximum upstream clavicle swing (deg) used for 6-DoF reach sharing.
pub const SIX_DOF_MAX_CLAVICLE_SWING_DEG: f32 = 25.0;
/// Maximum upstream spine3 (chest) swing (deg) used for 6-DoF reach sharing.
pub const SIX_DOF_MAX_SPINE_SWING_DEG: f32 = 12.0;
/// Default ergonomic wrist deviation clamp (deg) from the virtual T-pose neutral wrist.
pub const SIX_DOF_DEFAULT_MAX_WRIST_DEVIATION_DEG: f32 = 85.0;
/// Default ergonomic minimum elbow interior angle (deg) (max ~155 deg flexion).
pub const SIX_DOF_DEFAULT_MIN_ELBOW_INTERIOR_DEG: f32 = 25.0;
/// Angle (deg) between the forearm and the hand's distal axis that the wrist is allowed before
/// the elbow starts swivelling to relieve it. Authored constant: roughly the comfortable mid
/// range of wrist flexion and deviation, not a measured limit.
pub const SIX_DOF_WRIST_RELIEF_COMFORT_SWING_DEG: f32 = 22.0;
/// Largest elbow swivel (deg) away from the animated bend plane that wrist relief may apply.
pub const SIX_DOF_WRIST_RELIEF_MAX_SWIVEL_DEG: f32 = 80.0;

/// Fraction of axial wrist twist redistributed onto the forearm (`mid_idx`) on rigs without a
/// dedicated `RB_*_ForeArmRoll` helper bone (`Forearm 60% + Hand 40%`).
const SIX_DOF_FOREARM_ROLL_SHARE: f32 = 0.60;
/// Maximum forearm pronation/supination roll (deg) transferred onto `mid_idx` on non-helper rigs.
const SIX_DOF_MAX_FOREARM_ROLL_DEG: f32 = 75.0;
/// Maximum axial twist (deg) permitted at the elbow hinge (`SKEL_*_Forearm`) relative to
/// `mid_neutral_local_rot` when a dedicated mid-forearm roll helper bone (`RB_*_ForeArmRoll`)
/// is present, preventing `MH_*_OuterElbow` corkscrewing.
const SIX_DOF_MAX_ELBOW_HINGE_TWIST_DEG: f32 = 20.0;
/// Fraction of total forearm pronation/supination mirrored in object space onto `RB_*_ForeArmRoll`.
const SIX_DOF_HELPER_ROLL_SHARE: f32 = 0.50;
/// Maximum local twist (deg) written to `RB_*_ForeArmRoll`.
const SIX_DOF_HELPER_MAX_LOCAL_TWIST_DEG: f32 = 65.0;
/// Maximum anatomical hand axial pronation/supination twist (deg) permitted independently of
/// `max_wrist_deviation_deg` (flexion/deviation swing clamp).
const SIX_DOF_MAX_AXIAL_PRONATION_DEG: f32 = 115.0;

/// Extract the pure twist rotation component of `q` about unit `axis` (`q = swing * twist`).
fn extract_axial_twist_quat(q: Quat, axis: Vec3) -> Quat {
    let qn = if q.w < 0.0 { -q } else { q };
    let v = Vec3::new(qn.x, qn.y, qn.z);
    let proj = axis * v.dot(axis);
    let twist = Quat::from_xyzw(proj.x, proj.y, proj.z, qn.w);
    if twist.is_finite() && twist.length_squared() > 1e-10 {
        twist.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Signed twist angle (radians in `[-pi, pi]`) of `q` about unit `axis`.
#[inline]
fn signed_twist_rad(q: Quat, axis: Vec3) -> f32 {
    let tw = extract_axial_twist_quat(q, axis);
    let qn = if tw.w < 0.0 { -tw } else { tw };
    let v = Vec3::new(qn.x, qn.y, qn.z);
    let ang = 2.0 * v.dot(axis).atan2(qn.w);
    if ang.is_finite() { ang } else { 0.0 }
}

/// Convert a live RAGE `m_ObjectTransforms` bone rotation into Backlot canonical world space.
///
/// Strips the pre-aligned `live_rest_obj_rot` (`rest_root_to_live_root * rest_obj_rot`) and
/// conjugates by `R_z(pi)` uniformly for every bone (`SKEL_ROOT`, `Pelvis`, `Head`, limbs, etc.)
/// so stage IK and inertializers see exact upright canonical world orientations.
#[inline]
pub(crate) fn live_object_rot_to_canonical_world_rot(
    live_obj_rot: Quat,
    live_rest_obj_arr: [f32; 4],
    canon_root_q: Quat,
) -> Quat {
    let live_rest_obj_q = Quat::from_xyzw(
        live_rest_obj_arr[0],
        live_rest_obj_arr[1],
        live_rest_obj_arr[2],
        live_rest_obj_arr[3],
    );
    let delta_rage = if live_rest_obj_q.is_finite() && live_rest_obj_q.length_squared() > 1e-8 {
        (live_obj_rot * live_rest_obj_q.normalize().conjugate()).normalize()
    } else {
        live_obj_rot
    };
    let delta_canon = Quat::from_xyzw(
        -delta_rage.x,
        -delta_rage.y,
        delta_rage.z,
        delta_rage.w,
    );
    (canon_root_q * delta_canon).normalize()
}

/// Exact inverse of [`live_object_rot_to_canonical_world_rot`].
#[inline]
fn canonical_world_rot_to_live_object_rot(
    canon_world_rot: Quat,
    live_rest_q: Quat,
    canon_root_q: Quat,
) -> Quat {
    let delta_canon = (canon_root_q.conjugate() * canon_world_rot).normalize();
    let delta_rage = Quat::from_xyzw(
        -delta_canon.x,
        -delta_canon.y,
        delta_canon.z,
        delta_canon.w,
    );
    (delta_rage * live_rest_q).normalize()
}

/// Decompose a local end-bone rotation relative to `end_neutral` into `(swing_rad, signed_twist_rad)`
/// about `forearm_axis_opt`.
#[inline]
fn decompose_wrist_swing_and_twist(
    target_end_local: Quat,
    mut end_neutral: Quat,
    forearm_axis_opt: Option<Vec3>,
) -> (f32, f32) {
    if end_neutral.dot(target_end_local) < 0.0 {
        end_neutral = -end_neutral;
    }
    let delta = (target_end_local * end_neutral.conjugate()).normalize();
    if let Some(fa) = forearm_axis_opt {
        let twist = extract_axial_twist_quat(delta, fa);
        let swing = (twist.conjugate() * delta).normalize();
        let swing_ang = Quat::IDENTITY.angle_between(swing);
        let twist_ang = signed_twist_rad(twist, fa);
        (
            if swing_ang.is_finite() { swing_ang } else { 0.0 },
            twist_ang,
        )
    } else {
        let ang = Quat::IDENTITY.angle_between(delta);
        (if ang.is_finite() { ang } else { 0.0 }, 0.0)
    }
}

/// Precomputed two-bone geometry for zero-alloc continuous elbow swivel evaluation.
#[derive(Clone, Copy)]
struct TwoBoneSwivelGeom {
    upper_pos: Vec3,
    upper_parent_rot: Quat,
    upper_rot: Quat,
    mid_rot: Quat,
    v_upper_orig: Vec3,
    v_lower_orig: Vec3,
    upper_local_orig: Quat,
    mid_local_orig: Quat,
    l1: f32,
    clamped_dist: f32,
    dir: Vec3,
    anim_bend_axis: Vec3,
    cos_alpha: f32,
    sin_alpha: f32,
}

#[derive(Clone, Copy)]
struct SwivelEvalSample {
    bend: Vec3,
    forearm_dir_obj: Vec3,
    next_upper_local: Quat,
    next_mid_local: Quat,
    mid_obj_updated: Quat,
}

impl TwoBoneSwivelGeom {
    #[inline]
    fn eval_at_swivel(&self, psi: f32) -> Option<SwivelEvalSample> {
        let q_swivel = if psi.abs() > 1e-6 {
            Quat::from_axis_angle(self.dir, psi).normalize()
        } else {
            Quat::IDENTITY
        };
        let bend = q_swivel.mul_vec3(self.anim_bend_axis);
        let new_mid_pos = self.upper_pos
            + self.dir * (self.l1 * self.cos_alpha)
            + bend * (self.l1 * self.sin_alpha);
        let new_end_pos = self.upper_pos + self.dir * self.clamped_dist;
        let q_arc = safe_from_rotation_arc(
            q_swivel.mul_vec3(self.v_upper_orig),
            new_mid_pos - self.upper_pos,
        )?;
        let q_upper_obj = (q_arc * q_swivel).normalize();
        let v_lower_after_upper = q_upper_obj.mul_vec3(self.v_lower_orig);
        let forearm_vec_obj = new_end_pos - new_mid_pos;
        let q_mid_obj = safe_from_rotation_arc(v_lower_after_upper, forearm_vec_obj)?;
        let upper_local_delta =
            (self.upper_parent_rot.conjugate() * q_upper_obj * self.upper_parent_rot).normalize();
        let next_upper_local = (upper_local_delta * self.upper_local_orig).normalize();
        let upper_obj_updated = (q_upper_obj * self.upper_rot).normalize();
        let mid_local_delta =
            (upper_obj_updated.conjugate() * q_mid_obj * upper_obj_updated).normalize();
        let next_mid_local = (mid_local_delta * self.mid_local_orig).normalize();
        if !(next_upper_local.is_finite() && next_mid_local.is_finite()) {
            return None;
        }
        let q_total = (q_mid_obj * q_upper_obj).normalize();
        let mid_obj_updated = (q_total * self.mid_rot).normalize();
        let forearm_dir_obj = forearm_vec_obj.normalize_or_zero();
        Some(SwivelEvalSample {
            bend,
            forearm_dir_obj,
            next_upper_local,
            next_mid_local,
            mid_obj_updated,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_two_bone_swivel_geom(
    st: &SixDofChainState,
    upper_local_orig: Quat,
    mid_local_orig: Quat,
    target_obj: Vec3,
    pos_w: f32,
    is_leg: bool,
    min_elbow_interior_deg: f32,
) -> Option<(TwoBoneSwivelGeom, f32, f32)> {
    if !(target_obj.is_finite()
        && st.upper_pos.is_finite()
        && st.mid_pos.is_finite()
        && st.end_pos.is_finite())
    {
        return None;
    }
    let eff_target_obj = st.end_pos.lerp(target_obj, pos_w);
    let upper_pos = st.upper_pos;
    let v_upper_orig = st.mid_pos - upper_pos;
    let v_lower_orig = st.end_pos - st.mid_pos;
    let l1 = v_upper_orig.length();
    let l2 = v_lower_orig.length();
    let to_target = eff_target_obj - upper_pos;
    let raw_dist = to_target.length();
    if !(l1.is_finite()
        && l2.is_finite()
        && l1 > 0.05
        && l2 > 0.05
        && to_target.is_finite()
        && raw_dist.is_finite())
    {
        return None;
    }
    let mut clamped_dist = soft_stretch_ik_reach(raw_dist, l1, l2);
    if min_elbow_interior_deg.is_finite() && min_elbow_interior_deg > 0.0 {
        let cos_min = min_elbow_interior_deg.min(170.0).to_radians().cos();
        let d_min_sq = l1 * l1 + l2 * l2 - 2.0 * l1 * l2 * cos_min;
        if d_min_sq.is_finite() && d_min_sq > 0.0 {
            let max_reach = 0.992 * (l1 + l2);
            clamped_dist = clamped_dist.max(d_min_sq.sqrt().min(max_reach));
        }
    }
    let dir = if raw_dist > 1e-5 {
        to_target / raw_dist
    } else {
        Vec3::NEG_Z
    };
    let fallback_hint = if is_leg {
        Vec3::Y
    } else {
        let side = if upper_pos.x >= 0.0 { 1.0 } else { -1.0 };
        Vec3::new(side, -0.35, -0.65).normalize()
    };
    let hint_axis = {
        let proj = fallback_hint - dir * fallback_hint.dot(dir);
        if proj.is_finite() && proj.length_squared() > 1e-6 {
            proj.normalize()
        } else {
            let alt = if dir.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
            dir.cross(alt).normalize_or(Vec3::X)
        }
    };
    let cur_bend = v_upper_orig - dir * v_upper_orig.dot(dir);
    let anim_bend_axis = if cur_bend.is_finite() && cur_bend.length_squared() > 1e-5 {
        cur_bend.normalize()
    } else {
        hint_axis
    };
    let denom_alpha = 2.0 * l1 * clamped_dist;
    if !denom_alpha.is_finite() || denom_alpha <= 1e-6 {
        return None;
    }
    let cos_alpha = ((l1 * l1 + clamped_dist * clamped_dist - l2 * l2) / denom_alpha).clamp(-1.0, 1.0);
    let sin_alpha = (1.0 - cos_alpha * cos_alpha).max(0.0).sqrt();
    Some((
        TwoBoneSwivelGeom {
            upper_pos,
            upper_parent_rot: st.upper_parent_rot,
            upper_rot: st.upper_rot,
            mid_rot: st.mid_rot,
            v_upper_orig,
            v_lower_orig,
            upper_local_orig,
            mid_local_orig,
            l1,
            clamped_dist,
            dir,
            anim_bend_axis,
            cos_alpha,
            sin_alpha,
        },
        raw_dist,
        l1 + l2,
    ))
}

/// Evaluate continuous $C^1$ elbow swivel $\psi \in [-\pi, \pi]$ minimizing wrist swing/twist
/// excess, elbow-up posture excess, deviation from animated bend plane, and temporal delta.
#[allow(clippy::too_many_arguments)]
fn solve_continuous_elbow_swivel(
    geom: &TwoBoneSwivelGeom,
    target_live_obj_opt: Option<Quat>,
    pm_rot: Quat,
    desired_distal_world_opt: Option<Vec3>,
    end_neutral: Quat,
    forearm_axis_opt: Option<Vec3>,
    enable_wrist_relief: bool,
    prev_swivel_hint_rad: f32,
    coarse_samples: usize,
    refine_iters: usize,
) -> (f32, Option<SwivelEvalSample>) {
    let comfort_swing = SIX_DOF_WRIST_RELIEF_COMFORT_SWING_DEG.to_radians();
    let comfort_twist = 105.0_f32.to_radians();
    let max_swivel = SIX_DOF_WRIST_RELIEF_MAX_SWIVEL_DEG.to_radians();
    let prev_psi = if prev_swivel_hint_rad.is_finite() {
        prev_swivel_hint_rad.clamp(-max_swivel, max_swivel)
    } else {
        0.0
    };
    let w_swing = if enable_wrist_relief
        && (target_live_obj_opt.is_some() || desired_distal_world_opt.is_some())
    {
        24.0
    } else {
        0.0
    };
    let w_twist = if enable_wrist_relief && target_live_obj_opt.is_some() {
        1.0
    } else {
        0.0
    };
    let w_up = 0.05;
    let w_anim = 0.04;
    let w_temp = 0.35;

    let eval_cost = |psi: f32| -> Option<(f32, SwivelEvalSample)> {
        let solved = geom.eval_at_swivel(psi)?;
        let up_ex = (solved.bend.z - 0.35).max(0.0);
        let mut cost = w_up * up_ex * up_ex + w_anim * psi * psi + w_temp * (psi - prev_psi) * (psi - prev_psi);
        if w_swing > 0.0 {
            if let Some(desired_distal_w) = desired_distal_world_opt {
                let forearm_w = pm_rot.mul_vec3(solved.forearm_dir_obj).normalize_or_zero();
                if forearm_w.length_squared() > 1e-6 && desired_distal_w.length_squared() > 1e-6 {
                    let swing_ang = forearm_w.angle_between(desired_distal_w.normalize());
                    let swing_ex = (swing_ang - comfort_swing).max(0.0);
                    cost += w_swing * swing_ex * swing_ex;
                }
            } else if let Some(target_live_obj) = target_live_obj_opt {
                let target_end_local = (solved.mid_obj_updated.conjugate() * target_live_obj).normalize();
                let (swing_ang, twist_ang) =
                    decompose_wrist_swing_and_twist(target_end_local, end_neutral, forearm_axis_opt);
                let swing_ex = (swing_ang - comfort_swing).max(0.0);
                let twist_ex = (twist_ang.abs() - comfort_twist).max(0.0);
                cost += w_swing * swing_ex * swing_ex + w_twist * twist_ex * twist_ex;
            }
            if desired_distal_world_opt.is_some() {
                if let Some(target_live_obj) = target_live_obj_opt {
                    let target_end_local = (solved.mid_obj_updated.conjugate() * target_live_obj).normalize();
                    let (_, twist_ang) =
                        decompose_wrist_swing_and_twist(target_end_local, end_neutral, forearm_axis_opt);
                    let twist_ex = (twist_ang.abs() - comfort_twist).max(0.0);
                    cost += w_twist * twist_ex * twist_ex;
                }
            }
        }
        Some((cost, solved))
    };

    let mut best_psi = 0.0_f32;
    let mut best_res = eval_cost(0.0);
    if let Some((c0, _)) = best_res {
        if c0 <= 1e-9 {
            return (0.0, best_res.map(|(_, s)| s));
        }
    }

    let consider = |psi: f32,
                    best_psi: &mut f32,
                    best_res: &mut Option<(f32, SwivelEvalSample)>| {
        if let Some((c, s)) = eval_cost(psi) {
            if best_res.is_none_or(|(bc, _)| c < bc) {
                *best_psi = psi;
                *best_res = Some((c, s));
            }
        }
    };

    if prev_psi.abs() > 1e-4 {
        consider(prev_psi, &mut best_psi, &mut best_res);
    }
    let n = coarse_samples.max(4);
    let step0 = (2.0 * max_swivel) / n as f32;
    for i in 0..=n {
        let psi = -max_swivel + step0 * (i as f32);
        consider(psi, &mut best_psi, &mut best_res);
    }

    let mut half_span = step0;
    for _ in 0..refine_iters {
        let center = best_psi;
        for k in [-2.0_f32, -1.0, 1.0, 2.0] {
            let psi = (center + k * (half_span * 0.5)).clamp(-max_swivel, max_swivel);
            consider(psi, &mut best_psi, &mut best_res);
        }
        half_span *= 0.38;
    }

    (best_psi, best_res.map(|(_, s)| s))
}

/// Mutable zero-allocation working copy of one 6-DoF chain's object-space state so upstream
/// reach-sharing rotations (spine3 / clavicle) can be propagated analytically without rebuilding
/// the full `object_transforms` hierarchy.
#[derive(Clone, Copy)]
struct SixDofChainState {
    clav_pos: Vec3,
    clav_rot: Quat,
    upper_parent_rot: Quat,
    upper_pos: Vec3,
    upper_rot: Quat,
    mid_pos: Vec3,
    mid_rot: Quat,
    end_pos: Vec3,
    end_rot: Quat,
}

impl SixDofChainState {
    /// Apply a rigid object-space rotation `q` about `pivot` to every chain element downstream of
    /// the rotated bone.
    #[inline]
    fn rotate_about(&mut self, q: Quat, pivot: Vec3, include_clavicle: bool) {
        let rot_p = |p: Vec3| pivot + q.mul_vec3(p - pivot);
        if include_clavicle {
            self.clav_pos = rot_p(self.clav_pos);
            self.clav_rot = (q * self.clav_rot).normalize();
        }
        self.upper_parent_rot = (q * self.upper_parent_rot).normalize();
        self.upper_pos = rot_p(self.upper_pos);
        self.upper_rot = (q * self.upper_rot).normalize();
        self.mid_pos = rot_p(self.mid_pos);
        self.mid_rot = (q * self.mid_rot).normalize();
        self.end_pos = rot_p(self.end_pos);
        self.end_rot = (q * self.end_rot).normalize();
    }
}

/// Minimal swing (`<= max_angle_rad`) about `pivot` moving `moving` toward `target` so that
/// `|target - moving'|` shrinks to `goal_dist` (analytic law-of-cosines solve on the sphere).
#[inline]
fn solve_upstream_reach_swing(
    pivot: Vec3,
    moving: Vec3,
    target: Vec3,
    goal_dist: f32,
    max_angle_rad: f32,
) -> Option<Quat> {
    let v0 = moving - pivot;
    let vt = target - pivot;
    let r = v0.length();
    let t = vt.length();
    if !r.is_finite() || !t.is_finite() || r <= 1e-4 || t <= 1e-4 || !goal_dist.is_finite() {
        return None;
    }
    let phi0 = (v0.dot(vt) / (r * t)).clamp(-1.0, 1.0).acos();
    let cos_goal = ((r * r + t * t - goal_dist * goal_dist) / (2.0 * r * t)).clamp(-1.0, 1.0);
    let phi_goal = cos_goal.acos();
    let theta = (phi0 - phi_goal).min(max_angle_rad.max(0.0));
    if !theta.is_finite() || theta <= 1e-5 {
        return None;
    }
    let axis = v0.cross(vt);
    let axis_len = axis.length();
    if !axis_len.is_finite() || axis_len <= 1e-6 {
        return None;
    }
    let q = Quat::from_axis_angle(axis / axis_len, theta);
    q.is_finite().then(|| q.normalize())
}

#[inline]
fn valid_chain_idx(idx: i16, len: usize, exclude: [usize; 3]) -> Option<usize> {
    if idx < 0 {
        return None;
    }
    let i = idx as usize;
    (i < len && !exclude.contains(&i)).then_some(i)
}

#[inline]
fn quat_from_arr_or_identity(arr: [f32; 4]) -> Quat {
    let q = Quat::from_xyzw(arr[0], arr[1], arr[2], arr[3]);
    if q.is_finite() && q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

#[inline]
fn write_local_rot(local: &mut RageTransformV, q: Quat) -> bool {
    if !q.is_finite() {
        return false;
    }
    local.rotation = [q.x, q.y, q.z, q.w];
    true
}

/// Zero-allocation Stage-2 6-DoF limb effector solver running directly on a live `RageTransformV`
/// skeleton (`crFrame::FastPoseAndUpdate` / `crSkeleton::Update`).
///
/// Uses a continuous $C^1$ elbow swivel optimizer (zero-alloc), analytic `AlignNormal` free-roll +
/// lever-arm solver, single damped `Full6DoF` wrist-clamp lever-arm re-solve, and clean forearm
/// pronation / `RB_*_ForeArmRoll` distribution relative to `mid_neutral_local_rot` and
/// `end_neutral_local_rot`.
pub fn apply_live_six_dof_effectors(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    effectors: &[Option<LiveSixDofEffector>; 4],
) -> usize {
    let mut swivels = [0.0f32; 4];
    apply_live_six_dof_effectors_with_swivels(
        local_transforms,
        object_transforms,
        parent_matrix,
        effectors,
        &mut swivels,
    )
}

/// Variant of [`apply_live_six_dof_effectors`] that outputs the solved elbow swivel angle (rad)
/// per limb slot into `out_swivels` for zero-alloc temporal persistence across frames.
pub fn apply_live_six_dof_effectors_with_swivels(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    effectors: &[Option<LiveSixDofEffector>; 4],
    out_swivels: &mut [f32; 4],
) -> usize {
    if !rage_mat34v_is_valid(parent_matrix) {
        return 0;
    }
    let pm_q = parent_matrix
        .to_bone_matrix_3x4()
        .to_transform_pod()
        .rotation_quat();
    let canon_root_q = (pm_q * Quat::from_rotation_z(core::f32::consts::PI)).normalize();
    let mut solved = 0usize;
    let mut saw_arm = false;
    let mut call_max_elbow_twist_deg = 0.0_f32;
    // `(spine3_idx, q_spine_obj, spine_pivot_obj)` applied earlier in this call.
    let mut spine_applied: Option<(usize, Quat, Vec3)> = None;
    let n_local = local_transforms.len();
    let n_obj = object_transforms.len();

    for (slot_i, eff_opt) in effectors.iter().enumerate() {
        let Some(eff) = eff_opt else {
            continue;
        };
        let pos_w = if eff.position_weight.is_finite() {
            eff.position_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ori_w = if eff.align_mode == 0 {
            0.0
        } else if eff.orientation_weight.is_finite() {
            eff.orientation_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if pos_w <= 1e-4 && ori_w <= 1e-4 {
            continue;
        }
        let upper_idx = eff.upper_idx as usize;
        let mid_idx = eff.mid_idx as usize;
        let end_idx = eff.end_idx as usize;
        if upper_idx >= n_local
            || mid_idx >= n_local
            || end_idx >= n_local
            || upper_idx >= n_obj
            || mid_idx >= n_obj
            || end_idx >= n_obj
            || upper_idx == mid_idx
            || mid_idx == end_idx
            || upper_idx == end_idx
        {
            continue;
        }
        let target_world = Vec3::from_array(eff.target_world);
        if !target_world.is_finite() {
            continue;
        }
        let chain_ids = [upper_idx, mid_idx, end_idx];
        let n_min = n_local.min(n_obj);
        let clav_idx = valid_chain_idx(eff.clavicle_idx, n_min, chain_ids);
        let spine_idx = valid_chain_idx(eff.spine3_idx, n_min, chain_ids)
            .filter(|&s| Some(s) != clav_idx);

        let upper_parent_rot = if eff.upper_parent_idx >= 0
            && (eff.upper_parent_idx as usize) < n_obj
        {
            object_transforms[eff.upper_parent_idx as usize].rotation_quat()
        } else {
            Quat::IDENTITY
        };
        let (clav_pos, clav_rot) = clav_idx.map_or((Vec3::ZERO, Quat::IDENTITY), |c| {
            (
                object_transforms[c].translation_vec3(),
                object_transforms[c].rotation_quat(),
            )
        });
        let mut st = SixDofChainState {
            clav_pos,
            clav_rot,
            upper_parent_rot,
            upper_pos: object_transforms[upper_idx].translation_vec3(),
            upper_rot: object_transforms[upper_idx].rotation_quat(),
            mid_pos: object_transforms[mid_idx].translation_vec3(),
            mid_rot: object_transforms[mid_idx].rotation_quat(),
            end_pos: object_transforms[end_idx].translation_vec3(),
            end_rot: object_transforms[end_idx].rotation_quat(),
        };
        // Pre-apply a spine3 rotation already written by an earlier effector this call.
        if let (Some(s), Some((applied_s, q_s, s_pivot))) = (spine_idx, spine_applied) {
            if s == applied_s {
                st.rotate_about(q_s, s_pivot, true);
            }
        }

        let orig_upper_local = local_transforms[upper_idx].rotation_quat();
        let orig_mid_local = local_transforms[mid_idx].rotation_quat();
        let orig_end_local = local_transforms[end_idx].rotation_quat();
        let roll_helper_idx = if !eff.is_leg && eff.forearm_roll_idx >= 0 {
            let idx = eff.forearm_roll_idx as usize;
            (idx < n_local && idx != mid_idx && idx != end_idx).then_some(idx)
        } else {
            None
        };
        let forearm_axis_opt = if !eff.is_leg {
            let forearm_vec = local_transforms[end_idx].translation_vec3();
            (forearm_vec.is_finite() && forearm_vec.length_squared() > 1e-6)
                .then(|| forearm_vec.normalize())
        } else {
            None
        };
        let mid_neutral = quat_from_arr_or_identity(eff.mid_neutral_local_rot);
        let end_neutral = quat_from_arr_or_identity(eff.end_neutral_local_rot);
        let distal_local = Vec3::from_array(eff.end_distal_axis_local);
        let has_distal_relief =
            !eff.is_leg && distal_local.is_finite() && distal_local.length_squared() > 0.25;

        let live_rest_q = quat_from_arr_or_identity(eff.end_live_rest_obj_rot);
        let cur_end_canon_world =
            live_object_rot_to_canonical_world_rot(st.end_rot, live_rest_q.to_array(), canon_root_q);
        let src_rot_loc = quat_from_arr_or_identity(eff.source_rot_local);
        let src_off_raw = Vec3::from_array(eff.source_offset_local);
        let src_off = if src_off_raw.is_finite() {
            src_off_raw
        } else {
            Vec3::ZERO
        };
        let has_src_off = src_off.length_squared() > 1e-10;

        let desired_end_canon_world = eff.target_rot_canon_world.and_then(|arr| {
            let q = Quat::from_xyzw(arr[0], arr[1], arr[2], arr[3]);
            (q.is_finite() && q.length_squared() > 1e-8).then(|| {
                let q_norm = q.normalize();
                let full_q = (q_norm * src_rot_loc.conjugate()).normalize();
                if eff.align_mode == 1 {
                    // AlignNormal: minimal swing taking socket `+Y` (`(cur_end * src_rot) * +Y`)
                    // to `tgt_axis = q_norm * +Y`, then optimize free roll `phi` around `tgt_axis`
                    // jointly over wrist comfort + lever-arm reach in one analytic pass.
                    let cur_axis = (cur_end_canon_world * src_rot_loc).mul_vec3(Vec3::Y);
                    let tgt_axis = q_norm.mul_vec3(Vec3::Y).normalize_or(Vec3::Y);
                    let q_base_end = safe_from_rotation_arc(cur_axis, tgt_axis)
                        .map(|swing| (swing * cur_end_canon_world).normalize())
                        .unwrap_or(full_q);

                    let swing_comfort = 50.0_f32.to_radians();
                    let twist_comfort = if roll_helper_idx.is_some() {
                        75.0_f32.to_radians()
                    } else {
                        60.0_f32.to_radians()
                    };

                    let eval_phi = |phi: f32| -> f32 {
                        let q_end = (Quat::from_axis_angle(tgt_axis, phi) * q_base_end).normalize();
                        let mut tq = q_end;
                        if cur_end_canon_world.dot(tq) < 0.0 {
                            tq = -tq;
                        }
                        let q_eff = if ori_w > 1e-4 {
                            cur_end_canon_world.slerp(tq, ori_w).normalize()
                        } else {
                            cur_end_canon_world
                        };
                        let target_live_cand =
                            canonical_world_rot_to_live_object_rot(q_eff, live_rest_q, canon_root_q);
                        let (mid_obj_cand, mid_local_cand, cand_psi, cand_bend_z, reach_ex) = if pos_w > 1e-4 {
                            let wrist_world = if has_src_off {
                                target_world - q_eff.mul_vec3(src_off)
                            } else {
                                target_world
                            };
                            let target_obj = world_to_entity_object(parent_matrix, wrist_world);
                            if let Some((geom, raw_dist, total_len)) = prepare_two_bone_swivel_geom(
                                &st,
                                orig_upper_local,
                                orig_mid_local,
                                target_obj,
                                pos_w,
                                eff.is_leg,
                                eff.min_elbow_interior_deg,
                            ) {
                                let rex = (raw_dist - 0.94 * total_len).max(0.0);
                                let (psi_c, sample_opt) = if !eff.is_leg {
                                    let pm_r = parent_matrix
                                        .to_bone_matrix_3x4()
                                        .to_transform_pod()
                                        .rotation_quat();
                                    let d_w = has_distal_relief
                                        .then(|| q_eff.mul_vec3(distal_local.normalize()));
                                    solve_continuous_elbow_swivel(
                                        &geom,
                                        Some(target_live_cand),
                                        pm_r,
                                        d_w,
                                        end_neutral,
                                        forearm_axis_opt,
                                        has_distal_relief,
                                        eff.prev_swivel_hint_rad,
                                        16,
                                        4,
                                    )
                                } else {
                                    (0.0, geom.eval_at_swivel(0.0))
                                };
                                sample_opt.map_or(
                                    (st.mid_rot, orig_mid_local, 0.0, 0.0, rex),
                                    |s| (s.mid_obj_updated, s.next_mid_local, psi_c, s.bend.z, rex),
                                )
                            } else {
                                (st.mid_rot, orig_mid_local, 0.0, 0.0, 0.0)
                            }
                        } else {
                            (st.mid_rot, orig_mid_local, 0.0, 0.0, 0.0)
                        };
                        let target_end_local_cand =
                            (mid_obj_cand.conjugate() * target_live_cand).normalize();
                        let (_swing_ang, twist_ang) = decompose_wrist_swing_and_twist(
                            target_end_local_cand,
                            end_neutral,
                            forearm_axis_opt,
                        );
                        let post_roll_end_local = if let Some(fa) = forearm_axis_opt {
                            let mid_twist_cur = extract_axial_twist_quat(mid_local_cand, fa);
                            let mid_twist_neutral = extract_axial_twist_quat(mid_neutral, fa);
                            let mid_twist_delta_rad = signed_twist_rad(
                                (mid_twist_neutral.conjugate() * mid_twist_cur).normalize(),
                                fa,
                            );
                            let delta_mid = if roll_helper_idx.is_some() {
                                let max_elbow = SIX_DOF_MAX_ELBOW_HINGE_TWIST_DEG.to_radians();
                                mid_twist_delta_rad.clamp(-max_elbow, max_elbow)
                                    - mid_twist_delta_rad
                            } else {
                                let total_twist = mid_twist_delta_rad + twist_ang;
                                let max_roll = SIX_DOF_MAX_FOREARM_ROLL_DEG.to_radians();
                                let goal_mid = (total_twist * SIX_DOF_FOREARM_ROLL_SHARE)
                                    .clamp(-max_roll, max_roll);
                                (goal_mid - mid_twist_delta_rad) * ori_w
                            };
                            let q_roll = Quat::from_axis_angle(fa, delta_mid).normalize();
                            (q_roll.conjugate() * target_end_local_cand).normalize()
                        } else {
                            target_end_local_cand
                        };
                        let (post_swing, post_twist) = decompose_wrist_swing_and_twist(
                            post_roll_end_local,
                            end_neutral,
                            forearm_axis_opt,
                        );
                        let swing_ex = (post_swing - swing_comfort).max(0.0);
                        let twist_ex = (post_twist.abs() - twist_comfort).max(0.0);
                        let clamp_pen = if eff.max_wrist_deviation_deg.is_finite()
                            && eff.max_wrist_deviation_deg > 0.0
                        {
                            let max_dev = eff.max_wrist_deviation_deg.min(180.0).to_radians();
                            if roll_helper_idx.is_some() && forearm_axis_opt.is_some() {
                                let max_twist = SIX_DOF_MAX_AXIAL_PRONATION_DEG.to_radians();
                                let s_ex = (post_swing - (max_dev - 0.10).max(0.0)).max(0.0);
                                let t_ex = (post_twist.abs() - (max_twist - 0.10).max(0.0)).max(0.0);
                                500.0 * (s_ex * s_ex + t_ex * t_ex)
                            } else {
                                let mut neutral = end_neutral;
                                if neutral.dot(post_roll_end_local) < 0.0 {
                                    neutral = -neutral;
                                }
                                let dev = neutral.angle_between(post_roll_end_local);
                                let dev_ex = (dev - (max_dev - 0.12).max(0.0)).max(0.0);
                                500.0 * dev_ex * dev_ex
                            }
                        } else {
                            0.0
                        };
                        let max_swivel = SIX_DOF_WRIST_RELIEF_MAX_SWIVEL_DEG.to_radians();
                        let prev_psi = if eff.prev_swivel_hint_rad.is_finite() {
                            eff.prev_swivel_hint_rad.clamp(-max_swivel, max_swivel)
                        } else {
                            0.0
                        };
                        let up_ex = (cand_bend_z - 0.35).max(0.0);
                        let swivel_pen = 0.50 * (cand_psi - prev_psi) * (cand_psi - prev_psi)
                            + 0.04 * cand_psi * cand_psi
                            + 0.05 * up_ex * up_ex;
                        8.0 * swing_ex * swing_ex
                            + 3.0 * twist_ex * twist_ex
                            + clamp_pen
                            + swivel_pen
                            + 100.0 * reach_ex * reach_ex
                            + 0.02 * phi * phi
                    };

                    let mut best_phi = 0.0_f32;
                    let mut best_cost = eval_phi(0.0);
                    if best_cost > 1e-9 {
                        let step0 = (2.0 * core::f32::consts::PI) / 24.0;
                        for i in 0..24 {
                            let phi = -core::f32::consts::PI + step0 * (i as f32 + 0.5);
                            let c = eval_phi(phi);
                            if c.is_finite() && c < best_cost {
                                best_cost = c;
                                best_phi = phi;
                            }
                        }
                        let mut half_span = step0;
                        for _ in 0..5 {
                            let center = best_phi;
                            for k in [-2.0_f32, -1.0, 1.0, 2.0] {
                                let phi = (center + k * (half_span * 0.5))
                                    .clamp(-core::f32::consts::PI, core::f32::consts::PI);
                                let c = eval_phi(phi);
                                if c.is_finite() && c < best_cost {
                                    best_cost = c;
                                    best_phi = phi;
                                }
                            }
                            half_span *= 0.38;
                        }
                    }
                    (Quat::from_axis_angle(tgt_axis, best_phi) * q_base_end).normalize()
                } else {
                    full_q
                }
            })
        });
        let eff_end_orient_canon = match desired_end_canon_world {
            Some(mut target_q) if ori_w > 1e-4 => {
                if cur_end_canon_world.dot(target_q) < 0.0 {
                    target_q = -target_q;
                }
                cur_end_canon_world.slerp(target_q, ori_w).normalize()
            }
            _ => cur_end_canon_world,
        };

        let end_target_world = if has_src_off {
            target_world - eff_end_orient_canon.mul_vec3(src_off)
        } else {
            target_world
        };

        let mut touched = false;

        if pos_w > 1e-4 {
            let init_target_obj = world_to_entity_object(parent_matrix, end_target_world);
            if init_target_obj.is_finite()
                && st.upper_pos.is_finite()
                && st.mid_pos.is_finite()
                && st.end_pos.is_finite()
            {
                let eff_init_target_obj = st.end_pos.lerp(init_target_obj, pos_w);
                // --- Upstream reach sharing (clavicle first, then spine3). ---
                let share = if eff.spine_reach_share.is_finite() {
                    eff.spine_reach_share.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let l1_pre = (st.mid_pos - st.upper_pos).length();
                let l2_pre = (st.end_pos - st.mid_pos).length();
                let comfort_reach = 0.94 * (l1_pre + l2_pre);
                let raw_dist_pre = (eff_init_target_obj - st.upper_pos).length();
                if share > 1e-4
                    && comfort_reach.is_finite()
                    && raw_dist_pre.is_finite()
                    && raw_dist_pre > comfort_reach
                    && (clav_idx.is_some() || spine_idx.is_some())
                {
                    let goal_dist = raw_dist_pre - share * (raw_dist_pre - comfort_reach);
                    if let Some(c) = clav_idx {
                        if let Some(q_c_full) = solve_upstream_reach_swing(
                            st.clav_pos,
                            st.upper_pos,
                            eff_init_target_obj,
                            goal_dist,
                            SIX_DOF_MAX_CLAVICLE_SWING_DEG.to_radians(),
                        ) {
                            let q_c = Quat::IDENTITY.slerp(q_c_full, pos_w).normalize();
                            let l_c = local_transforms[c].rotation_quat();
                            let p_c = (st.clav_rot * l_c.conjugate()).normalize();
                            let next_c = ((p_c.conjugate() * q_c * p_c).normalize() * l_c).normalize();
                            if write_local_rot(&mut local_transforms[c], next_c) {
                                let pivot = st.clav_pos;
                                st.rotate_about(q_c, pivot, false);
                                st.clav_rot = (q_c * st.clav_rot).normalize();
                                touched = true;
                            }
                        }
                    }
                    if let Some(s) = spine_idx {
                        let remaining = (eff_init_target_obj - st.upper_pos).length();
                        if spine_applied.is_none() && remaining > goal_dist + 1e-4 {
                            let s_pos = object_transforms[s].translation_vec3();
                            let s_rot = object_transforms[s].rotation_quat();
                            if let Some(q_s_full) = solve_upstream_reach_swing(
                                s_pos,
                                st.upper_pos,
                                eff_init_target_obj,
                                goal_dist,
                                SIX_DOF_MAX_SPINE_SWING_DEG.to_radians(),
                            ) {
                                let q_s = Quat::IDENTITY.slerp(q_s_full, pos_w).normalize();
                                let l_s = local_transforms[s].rotation_quat();
                                let p_s = (s_rot * l_s.conjugate()).normalize();
                                let next_s =
                                    ((p_s.conjugate() * q_s * p_s).normalize() * l_s).normalize();
                                if write_local_rot(&mut local_transforms[s], next_s) {
                                    st.rotate_about(q_s, s_pos, true);
                                    spine_applied = Some((s, q_s, s_pos));
                                    touched = true;
                                }
                            }
                        }
                    }
                }
            }
        }

        let target_live_obj_opt = if ori_w > 1e-4 && desired_end_canon_world.is_some() {
            Some(canonical_world_rot_to_live_object_rot(
                eff_end_orient_canon,
                live_rest_q,
                canon_root_q,
            ))
        } else {
            None
        };

        let pm_rot = parent_matrix
            .to_bone_matrix_3x4()
            .to_transform_pod()
            .rotation_quat();
        let desired_distal_world_opt = if has_distal_relief {
            desired_end_canon_world.map(|q| q.mul_vec3(distal_local.normalize()))
        } else {
            None
        };

        let mut mid_obj_updated = st.mid_rot;
        let mut solved_psi = 0.0_f32;

        if pos_w > 1e-4 {
            let target_obj = world_to_entity_object(parent_matrix, end_target_world);
            if let Some((geom, _, _)) = prepare_two_bone_swivel_geom(
                &st,
                orig_upper_local,
                orig_mid_local,
                target_obj,
                pos_w,
                eff.is_leg,
                eff.min_elbow_interior_deg,
            ) {
                let (psi, solved_two_bone) = if !eff.is_leg {
                    solve_continuous_elbow_swivel(
                        &geom,
                        target_live_obj_opt,
                        pm_rot,
                        desired_distal_world_opt,
                        end_neutral,
                        forearm_axis_opt,
                        has_distal_relief,
                        eff.prev_swivel_hint_rad,
                        16,
                        4,
                    )
                } else {
                    (0.0, geom.eval_at_swivel(0.0))
                };
                solved_psi = psi;
                if let Some(sample) = solved_two_bone {
                    write_local_rot(&mut local_transforms[upper_idx], sample.next_upper_local);
                    write_local_rot(&mut local_transforms[mid_idx], sample.next_mid_local);
                    mid_obj_updated = sample.mid_obj_updated;
                    touched = true;
                }
            }
        }
        if !eff.is_leg && slot_i < 4 {
            out_swivels[slot_i] = solved_psi;
        }

        let mut wrist_was_clamped = false;
        if ori_w > 1e-4 {
            if let Some(target_end_canon) = desired_end_canon_world {
                let target_live_obj =
                    canonical_world_rot_to_live_object_rot(target_end_canon, live_rest_q, canon_root_q);
                let mut target_end_local =
                    (mid_obj_updated.conjugate() * target_live_obj).normalize();
                let mut cur_end_local = orig_end_local;

                if let Some(forearm_axis) = forearm_axis_opt {
                    let cur_mid = local_transforms[mid_idx].rotation_quat();
                    let mid_twist_cur = extract_axial_twist_quat(cur_mid, forearm_axis);
                    let mid_twist_neutral = extract_axial_twist_quat(mid_neutral, forearm_axis);
                    let mid_twist_delta =
                        (mid_twist_neutral.conjugate() * mid_twist_cur).normalize();
                    let mid_twist_delta_rad = signed_twist_rad(mid_twist_delta, forearm_axis);
                    let hand_delta_pre = (target_end_local * end_neutral.conjugate()).normalize();
                    let hand_twist_delta_rad = signed_twist_rad(hand_delta_pre, forearm_axis);
                    let total_desired_twist_rad = mid_twist_delta_rad + hand_twist_delta_rad;

                    if roll_helper_idx.is_some() {
                        // RAGE 8/9 rigs with `RB_*_ForeArmRoll`: keep elbow hinge axial twist
                        // relative to `mid_neutral_local_rot` within `<= 20 deg` so `MH_*_OuterElbow`
                        // never corkscrews, transferring any excess cleanly downstream.
                        let max_elbow_twist = SIX_DOF_MAX_ELBOW_HINGE_TWIST_DEG.to_radians();
                        if mid_twist_delta_rad.abs() > max_elbow_twist {
                            let target_mid_twist_rad =
                                mid_twist_delta_rad.clamp(-max_elbow_twist, max_elbow_twist);
                            let delta_mid_rad = target_mid_twist_rad - mid_twist_delta_rad;
                            let q_unroll =
                                Quat::from_axis_angle(forearm_axis, delta_mid_rad).normalize();
                            let next_mid = (cur_mid * q_unroll).normalize();
                            if next_mid.is_finite()
                                && write_local_rot(&mut local_transforms[mid_idx], next_mid)
                            {
                                mid_obj_updated = (mid_obj_updated * q_unroll).normalize();
                                target_end_local =
                                    (q_unroll.conjugate() * target_end_local).normalize();
                                cur_end_local =
                                    (q_unroll.conjugate() * cur_end_local).normalize();
                                touched = true;
                            }
                        }
                    } else {
                        // Simple/custom rigs without `RB_*_ForeArmRoll`: share total pronation
                        // kinematically `Forearm (60%, clamped <= 75 deg) + Hand (40%)` relative
                        // to `mid_neutral_local_rot` / `end_neutral_local_rot`.
                        let max_roll = SIX_DOF_MAX_FOREARM_ROLL_DEG.to_radians();
                        let goal_mid_twist_rad = (total_desired_twist_rad
                            * SIX_DOF_FOREARM_ROLL_SHARE)
                            .clamp(-max_roll, max_roll);
                        let desired_mid_twist_rad = mid_twist_delta_rad
                            + (goal_mid_twist_rad - mid_twist_delta_rad) * ori_w;
                        let delta_mid_rad = desired_mid_twist_rad - mid_twist_delta_rad;
                        if delta_mid_rad.is_finite() && delta_mid_rad.abs() > 1e-4 {
                            let q_roll =
                                Quat::from_axis_angle(forearm_axis, delta_mid_rad).normalize();
                            let next_mid_rolled = (cur_mid * q_roll).normalize();
                            if next_mid_rolled.is_finite()
                                && write_local_rot(&mut local_transforms[mid_idx], next_mid_rolled)
                            {
                                mid_obj_updated = (mid_obj_updated * q_roll).normalize();
                                target_end_local =
                                    (q_roll.conjugate() * target_end_local).normalize();
                                cur_end_local =
                                    (q_roll.conjugate() * cur_end_local).normalize();
                                touched = true;
                            }
                        }
                    }
                }

                // Ergonomic wrist clamp around `end_neutral_local_rot`.
                if eff.max_wrist_deviation_deg.is_finite() && eff.max_wrist_deviation_deg > 0.0 {
                    let mut neutral = end_neutral;
                    if neutral.dot(target_end_local) < 0.0 {
                        neutral = -neutral;
                    }
                    let max_dev = eff.max_wrist_deviation_deg.min(180.0).to_radians();
                    if let (Some(_), Some(forearm_axis)) = (roll_helper_idx, forearm_axis_opt) {
                        let delta = (target_end_local * neutral.conjugate()).normalize();
                        let mut twist = extract_axial_twist_quat(delta, forearm_axis);
                        let mut swing = (twist.conjugate() * delta).normalize();
                        let twist_ang = Quat::IDENTITY.angle_between(twist);
                        let max_twist = SIX_DOF_MAX_AXIAL_PRONATION_DEG.to_radians();
                        if twist_ang.is_finite() && twist_ang > max_twist && twist_ang > 1e-6 {
                            twist = Quat::IDENTITY
                                .slerp(twist, (max_twist / twist_ang).clamp(0.0, 1.0))
                                .normalize();
                            wrist_was_clamped = true;
                        }
                        let swing_ang = Quat::IDENTITY.angle_between(swing);
                        if swing_ang.is_finite() && swing_ang > max_dev && swing_ang > 1e-6 {
                            swing = Quat::IDENTITY
                                .slerp(swing, (max_dev / swing_ang).clamp(0.0, 1.0))
                                .normalize();
                            wrist_was_clamped = true;
                        }
                        if wrist_was_clamped {
                            target_end_local = (twist * swing * neutral).normalize();
                        }
                    } else {
                        let dev = neutral.angle_between(target_end_local);
                        if dev.is_finite() && dev > max_dev && dev > 1e-6 {
                            target_end_local =
                                neutral.slerp(target_end_local, max_dev / dev).normalize();
                            wrist_was_clamped = true;
                        }
                    }
                }

                if wrist_was_clamped {
                    SIX_DOF_WRIST_CLAMPED_TOTAL.fetch_add(1, Ordering::Relaxed);
                }

                if cur_end_local.dot(target_end_local) < 0.0 {
                    target_end_local = -target_end_local;
                }
                let next_end_local = cur_end_local.slerp(target_end_local, ori_w).normalize();
                if write_local_rot(&mut local_transforms[end_idx], next_end_local) {
                    touched = true;
                }

                // Single damped re-solve of the 2-bone arm for `Full6DoF` when wrist clamp shifted
                // the rigid prop lever arm (`src_off != 0`).
                let mut final_end_local = next_end_local;
                if eff.align_mode == 2 && wrist_was_clamped && pos_w > 1e-4 && has_src_off {
                    let actual_end_live_obj = (mid_obj_updated * next_end_local).normalize();
                    let actual_end_canon_world = live_object_rot_to_canonical_world_rot(
                        actual_end_live_obj,
                        live_rest_q.to_array(),
                        canon_root_q,
                    );
                    let resolved_end_target_world =
                        target_world - actual_end_canon_world.mul_vec3(src_off);
                    if (resolved_end_target_world - end_target_world).length() > 0.0005 {
                        let target_obj_res =
                            world_to_entity_object(parent_matrix, resolved_end_target_world);
                        if let Some((geom_res, _, _)) = prepare_two_bone_swivel_geom(
                            &st,
                            orig_upper_local,
                            orig_mid_local,
                            target_obj_res,
                            pos_w,
                            eff.is_leg,
                            eff.min_elbow_interior_deg,
                        ) {
                            if let Some(sample_res) = geom_res.eval_at_swivel(solved_psi) {
                                let next_u_res = sample_res.next_upper_local;
                                let next_m_res = sample_res.next_mid_local;
                                let mut mid_obj_res = sample_res.mid_obj_updated;
                                write_local_rot(&mut local_transforms[upper_idx], next_u_res);
                                write_local_rot(&mut local_transforms[mid_idx], next_m_res);
                                // Preserve the already-applied forearm twist offset on `mid_idx`.
                                if let Some(forearm_axis) = forearm_axis_opt {
                                    let res_mid_twist = extract_axial_twist_quat(next_m_res, forearm_axis);
                                    let prev_mid_twist = extract_axial_twist_quat(
                                        local_transforms[mid_idx].rotation_quat(),
                                        forearm_axis,
                                    );
                                    let mid_twist_neutral =
                                        extract_axial_twist_quat(mid_neutral, forearm_axis);
                                    let mid_twist_delta =
                                        (mid_twist_neutral.conjugate() * prev_mid_twist).normalize();
                                    let mid_twist_rad =
                                        signed_twist_rad(mid_twist_delta, forearm_axis);
                                    let max_elbow_twist =
                                        SIX_DOF_MAX_ELBOW_HINGE_TWIST_DEG.to_radians();
                                    if roll_helper_idx.is_some()
                                        && mid_twist_rad.abs() > max_elbow_twist
                                    {
                                        let res_delta =
                                            (mid_twist_neutral.conjugate() * res_mid_twist).normalize();
                                        let res_rad = signed_twist_rad(res_delta, forearm_axis);
                                        let clamped_rad =
                                            res_rad.clamp(-max_elbow_twist, max_elbow_twist);
                                        let q_unroll = Quat::from_axis_angle(
                                            forearm_axis,
                                            clamped_rad - res_rad,
                                        )
                                        .normalize();
                                        let nm = (next_m_res * q_unroll).normalize();
                                        if nm.is_finite()
                                            && write_local_rot(&mut local_transforms[mid_idx], nm)
                                        {
                                            mid_obj_res = (mid_obj_res * q_unroll).normalize();
                                        }
                                    }
                                }
                                let end_local_res =
                                    (mid_obj_res.conjugate() * actual_end_live_obj).normalize();
                                if write_local_rot(&mut local_transforms[end_idx], end_local_res) {
                                    final_end_local = end_local_res;
                                }
                                mid_obj_updated = mid_obj_res;
                                let _ = mid_obj_updated;
                            }
                        }
                    }
                }

                // Drive `RB_*_ForeArmRoll` (`rb_idx`) local twist to
                // `clamp(0.50 * total_twist - applied_mid_twist_delta, -65°, 65°)` so its
                // object-space skin twist sits at 50% between elbow and wrist with zero double-counting.
                if let (Some(roll_idx), Some(forearm_axis)) = (roll_helper_idx, forearm_axis_opt) {
                    let final_mid = local_transforms[mid_idx].rotation_quat();
                    let mid_twist_cur = extract_axial_twist_quat(final_mid, forearm_axis);
                    let mid_twist_neutral = extract_axial_twist_quat(mid_neutral, forearm_axis);
                    let applied_mid_twist_delta_rad = signed_twist_rad(
                        (mid_twist_neutral.conjugate() * mid_twist_cur).normalize(),
                        forearm_axis,
                    );
                    let final_hand_twist_rad = signed_twist_rad(
                        (final_end_local * end_neutral.conjugate()).normalize(),
                        forearm_axis,
                    );
                    let total_twist_rad = applied_mid_twist_delta_rad + final_hand_twist_rad;
                    let max_helper = SIX_DOF_HELPER_MAX_LOCAL_TWIST_DEG.to_radians();
                    let helper_twist_rad = (SIX_DOF_HELPER_ROLL_SHARE * total_twist_rad
                        - applied_mid_twist_delta_rad)
                        .clamp(-max_helper, max_helper);
                    let q_helper = if helper_twist_rad.is_finite() && helper_twist_rad.abs() > 1e-4 {
                        Quat::from_axis_angle(forearm_axis, helper_twist_rad).normalize()
                    } else {
                        Quat::IDENTITY
                    };
                    if q_helper.is_finite()
                        && write_local_rot(&mut local_transforms[roll_idx], q_helper)
                    {
                        touched = true;
                    }
                }
            }
        }

        if !eff.is_leg {
            saw_arm = true;
            if let Some(forearm_axis) = forearm_axis_opt {
                let final_mid = local_transforms[mid_idx].rotation_quat();
                let mid_twist_cur = extract_axial_twist_quat(final_mid, forearm_axis);
                let mid_twist_neutral = extract_axial_twist_quat(mid_neutral, forearm_axis);
                let twist_deg = signed_twist_rad(
                    (mid_twist_neutral.conjugate() * mid_twist_cur).normalize(),
                    forearm_axis,
                )
                .abs()
                .to_degrees();
                if twist_deg.is_finite() {
                    call_max_elbow_twist_deg = call_max_elbow_twist_deg.max(twist_deg);
                }
            }
        }

        if touched {
            solved += 1;
        }
    }

    if saw_arm {
        let millideg = (call_max_elbow_twist_deg * 1000.0).round().clamp(0.0, u32::MAX as f32) as u32;
        MAX_ELBOW_TWIST_MILLIDEG.store(millideg, Ordering::Relaxed);
    }

    solved
}

/// Zero-allocation Stage-2 solver for non-limb axial 6-DoF effectors (`SKEL_Head`, `SKEL_Pelvis`,
/// `SKEL_Spine0..3`) honoring `align_mode` (`0 = PositionOnly`, `1 = AlignNormal`, `2 = Full6DoF`).
pub fn apply_live_axial_effectors(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    effectors: &[Option<LiveAxialEffector>; 3],
) -> usize {
    apply_live_axial_effectors_filtered(
        local_transforms,
        object_transforms,
        parent_matrix,
        effectors,
        None,
    )
}

/// Pass-1 axial solver: applies ONLY `is_pelvis` axial effectors so hip origins in
/// `m_ObjectTransforms` reflect both pelvis translation and pelvis rotation before leg/arm IK.
pub fn apply_live_pelvis_axial_effectors(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    effectors: &[Option<LiveAxialEffector>; 3],
) -> usize {
    apply_live_axial_effectors_filtered(
        local_transforms,
        object_transforms,
        parent_matrix,
        effectors,
        Some(true),
    )
}

/// Pass-2 axial solver: applies ONLY non-pelvis axial effectors (`Head` / `Spine`) after leg IK.
pub fn apply_live_non_pelvis_axial_effectors(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    effectors: &[Option<LiveAxialEffector>; 3],
) -> usize {
    apply_live_axial_effectors_filtered(
        local_transforms,
        object_transforms,
        parent_matrix,
        effectors,
        Some(false),
    )
}

fn apply_live_axial_effectors_filtered(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    effectors: &[Option<LiveAxialEffector>; 3],
    pelvis_filter: Option<bool>,
) -> usize {
    if !rage_mat34v_is_valid(parent_matrix) {
        return 0;
    }
    let pm_q = parent_matrix
        .to_bone_matrix_3x4()
        .to_transform_pod()
        .rotation_quat();
    let canon_root_q = (pm_q * Quat::from_rotation_z(core::f32::consts::PI)).normalize();
    let n_local = local_transforms.len();
    let n_obj = object_transforms.len();
    let mut solved = 0usize;

    for eff_opt in effectors {
        let Some(eff) = eff_opt else {
            continue;
        };
        if let Some(want_pelvis) = pelvis_filter {
            if eff.is_pelvis != want_pelvis {
                continue;
            }
        }
        let bone_idx = eff.bone_idx as usize;
        if bone_idx >= n_local || bone_idx >= n_obj {
            continue;
        }
        let pos_w = if eff.position_weight.is_finite() {
            eff.position_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ori_w = if eff.align_mode == 0 {
            0.0
        } else if eff.orientation_weight.is_finite() {
            eff.orientation_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if pos_w <= 1e-4 && ori_w <= 1e-4 {
            continue;
        }
        let target_world = Vec3::from_array(eff.target_world);
        if !target_world.is_finite() {
            continue;
        }

        let parent_obj_rot = if eff.parent_idx >= 0 && (eff.parent_idx as usize) < n_obj {
            object_transforms[eff.parent_idx as usize].rotation_quat()
        } else {
            Quat::IDENTITY
        };
        let cur_obj_rot = object_transforms[bone_idx].rotation_quat();
        let cur_obj_pos = object_transforms[bone_idx].translation_vec3();
        let live_rest_q = quat_from_arr_or_identity(eff.live_rest_obj_rot);
        let cur_canon_world = live_object_rot_to_canonical_world_rot(
            cur_obj_rot,
            live_rest_q.to_array(),
            canon_root_q,
        );
        let src_rot_loc = quat_from_arr_or_identity(eff.source_rot_local);
        let src_off = Vec3::from_array(eff.source_offset_local);

        let mut touched = false;

        // 1. Orientation alignment (Full6DoF or swing-only AlignNormal) when requested.
        let desired_canon = eff.target_rot_canon_world.and_then(|arr| {
            let q = Quat::from_xyzw(arr[0], arr[1], arr[2], arr[3]);
            (q.is_finite() && q.length_squared() > 1e-8).then(|| {
                let q_norm = q.normalize();
                let full_q = (q_norm * src_rot_loc.conjugate()).normalize();
                if eff.align_mode == 1 {
                    let cur_axis = (cur_canon_world * src_rot_loc).mul_vec3(Vec3::Y);
                    let tgt_axis = q_norm.mul_vec3(Vec3::Y);
                    safe_from_rotation_arc(cur_axis, tgt_axis)
                        .map(|swing| (swing * cur_canon_world).normalize())
                        .unwrap_or(full_q)
                } else {
                    full_q
                }
            })
        });
        let eff_orient_canon = match desired_canon {
            Some(mut target_q) if ori_w > 1e-4 => {
                if cur_canon_world.dot(target_q) < 0.0 {
                    target_q = -target_q;
                }
                cur_canon_world.slerp(target_q, ori_w).normalize()
            }
            _ => cur_canon_world,
        };

        if ori_w > 1e-4 {
            if let Some(target_canon) = desired_canon {
                let target_live_obj = canonical_world_rot_to_live_object_rot(
                    target_canon,
                    live_rest_q,
                    canon_root_q,
                );
                let mut target_local = (parent_obj_rot.conjugate() * target_live_obj).normalize();
                let cur_local = local_transforms[bone_idx].rotation_quat();
                if cur_local.dot(target_local) < 0.0 {
                    target_local = -target_local;
                }
                let next_local = cur_local.slerp(target_local, ori_w).normalize();
                if write_local_rot(&mut local_transforms[bone_idx], next_local) {
                    touched = true;
                }
            }
        }

        // 2. Position tracking: pelvis translates smoothly in parent space; head/spine aim their
        //    canonical forward axis (`-Y`) toward `target_world` whenever `pos_w > 1e-4` and
        //    `desired_canon.is_none()` (or `ori_w < 1.0`, blending smoothly).
        if pos_w > 1e-4 && cur_obj_pos.is_finite() {
            if eff.is_pelvis {
                let bone_target_world = if src_off.is_finite() && src_off.length_squared() > 1e-10 {
                    target_world - eff_orient_canon.mul_vec3(src_off)
                } else {
                    target_world
                };
                let target_obj = world_to_entity_object(parent_matrix, bone_target_world);
                let delta_obj = (target_obj - cur_obj_pos) * pos_w;
                if delta_obj.is_finite() && delta_obj.length_squared() > 1e-10 {
                    let clamped_obj = Vec3::new(
                        delta_obj.x.clamp(-0.60, 0.60),
                        delta_obj.y.clamp(-0.60, 0.60),
                        delta_obj.z.clamp(-0.60, 0.60),
                    );
                    let delta_local = parent_obj_rot.conjugate().mul_vec3(clamped_obj);
                    if delta_local.is_finite() {
                        local_transforms[bone_idx].translation[0] += delta_local.x;
                        local_transforms[bone_idx].translation[1] += delta_local.y;
                        local_transforms[bone_idx].translation[2] += delta_local.z;
                        touched = true;
                    }
                }
            } else if desired_canon.is_none() || ori_w < 1.0 - 1e-4 {
                let aim_w = if desired_canon.is_some() {
                    pos_w * (1.0 - ori_w)
                } else {
                    pos_w
                };
                let target_obj = world_to_entity_object(parent_matrix, target_world);
                let to_target_obj = target_obj - cur_obj_pos;
                if to_target_obj.is_finite() && to_target_obj.length_squared() > 1e-6 && aim_w > 1e-4 {
                    let to_target_world = pm_q.mul_vec3(to_target_obj).normalize_or(Vec3::NEG_Y);
                    let cur_fwd_world = eff_orient_canon.mul_vec3(Vec3::NEG_Y);
                    if let Some(swing_world) = safe_from_rotation_arc(cur_fwd_world, to_target_world)
                    {
                        let ang = Quat::IDENTITY.angle_between(swing_world);
                        let max_rad = 45.0_f32.to_radians();
                        let scale = if ang > max_rad && ang > 1e-5 {
                            max_rad / ang
                        } else {
                            1.0
                        };
                        let clamped_swing =
                            Quat::IDENTITY.slerp(swing_world, (aim_w * scale).clamp(0.0, 1.0));
                        let target_canon = (clamped_swing * eff_orient_canon).normalize();
                        let target_live_obj = canonical_world_rot_to_live_object_rot(
                            target_canon,
                            live_rest_q,
                            canon_root_q,
                        );
                        let target_local =
                            (parent_obj_rot.conjugate() * target_live_obj).normalize();
                        if write_local_rot(&mut local_transforms[bone_idx], target_local) {
                            touched = true;
                        }
                    }
                }
            }
        }

        if touched {
            solved += 1;
        }
    }

    solved
}

/// Zero-allocation combined Stage-2 pelvis offset + analytic 2-bone IK pass on a live
/// `RageTransformV` skeleton.
///
/// Note: Callers with an FK hierarchy rebuilder (`crSkeleton::Update`) should invoke
/// [`apply_live_pelvis_offset`], rebuild `object_transforms`, and then invoke
/// [`apply_live_two_bone_ik_pins`] so hip origins reflect the shifted pelvis before leg IK solves.
#[allow(clippy::too_many_arguments)]
pub fn apply_live_pelvis_offset_and_ik(
    local_transforms: &mut [RageTransformV],
    object_transforms: &[RageTransformV],
    parent_matrix: &RageMat34V,
    pelvis_idx: u16,
    pelvis_parent_idx: i16,
    pelvis_offset_world: Option<([f32; 3], f32)>,
    pins: &[Option<LiveTwoBoneIkPin>; 4],
) -> usize {
    let mut ops = 0usize;
    let pelvis_delta_obj = if let Some(delta_obj) = apply_live_pelvis_offset_inner(
        local_transforms,
        object_transforms,
        parent_matrix,
        pelvis_idx,
        pelvis_parent_idx,
        pelvis_offset_world,
    ) {
        ops += 1;
        delta_obj
    } else {
        Vec3::ZERO
    };
    ops += apply_live_two_bone_ik_pins_with_pelvis_delta(
        local_transforms,
        object_transforms,
        parent_matrix,
        pins,
        pelvis_delta_obj,
    );
    ops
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

/// Default RAGE secondary/physics/helper bone name prefixes preserved for native cloth/muscle/rig
/// solvers unless explicitly driven by an active Backlot layer.
pub const DEFAULT_PHYSICS_BONE_PREFIXES: &[&str] = &[
    "PH_", "MH_", "CLOTH_", "HAIR_", "RB_", "SH_", "OH_", "GC_", "CP_",
];

/// Canonical anatomical soft-tissue helper-bone IDs allowed through the `MH_*` / physics-bone
/// preservation filter on live RAGE 8/9 profiles (`GameTargetProfile::rdr2_testbed` and
/// `gta6_default`), while continuing to protect native cloth, hair, coat-tail, and weapon-prop
/// physics bones (`PH_*`, `CLOTH_*`, `HAIR_*`, `RB_*`, `SH_*`, `OH_*`, `GC_*`, `CP_*`).
pub fn default_soft_tissue_helper_bone_ids() -> Vec<u16> {
    const NAMES: &[&str] = &[
        "@role:aux.chest_l",
        "@role:aux.chest_r",
        "@role:aux.glute_l",
        "@role:aux.glute_r",
        "@role:aux.belly",
        "@role:aux.pelvis_ring_top",
        "@role:aux.pelvis_ring_bot",
        "@role:aux.pelvis_ring_l",
        "@role:aux.pelvis_ring_r",
        "@role:aux.labia_l",
        "@role:aux.labia_r",
        "@role:aux.perineum",
        "@role:aux.sphincter_ring",
        "@role:aux.genital_chain",
        "MH_L_Breast",
        "MH_R_Breast",
        "MH_L_Pec",
        "MH_R_Pec",
        "MH_L_Glute",
        "MH_R_Glute",
        "MH_L_Buttock",
        "MH_R_Buttock",
        "MH_L_Butt",
        "MH_R_Butt",
        "MH_Belly",
        "MH_Stomach",
        "MH_Abdomen",
        "MH_Pelvis",
        "MH_L_Hip",
        "MH_R_Hip",
    ];
    let mut ids: Vec<u16> = NAMES
        .iter()
        .map(|n| backlot_bridge::resolve_bone_id(n))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Returns `true` when a secondary/physics/helper bone matching any prefix in `prefixes` should
/// be preserved by the native solver rather than overwritten by procedural animation, unless its
/// `bone_id` is present in `explicitly_driven_bones`.
pub fn should_preserve_physics_bone_with_prefixes(
    bone_name: &str,
    prefixes: &[String],
    explicitly_driven_bones: &[u16],
    bone_id: u16,
) -> bool {
    if explicitly_driven_bones.contains(&bone_id) {
        return false;
    }
    prefixes
        .iter()
        .any(|p| !p.is_empty() && bone_name.starts_with(p.as_str()))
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
    DEFAULT_PHYSICS_BONE_PREFIXES
        .iter()
        .any(|p| bone_name.starts_with(p))
}

/// Multi-pass `crSkeleton::Update` hook execution order matching RAGE 8/9 animation pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CrSkeletonPassOrder {
    /// Runs after clip evaluation, before matrix skinning and cloth simulation.
    PostAnimPreSkinning,
    /// Runs after the pre-IK base-pose snapshot, before `PostFacialAndHelper` and live IK.
    PostBasePoseProcedural,
    /// Runs after RAGE's facial rig (`FACIAL_*`/`FB_*`) and `MH_*`/`RB_*`/`AUX_*` helper solver passes.
    PostFacialAndHelper,
}

/// Returns `true` if `bone_name` belongs to the post-facial / helper pass (`FACIAL_*`, `FB_*`,
/// `MH_*`, `RB_*`, or `AUX_*`).
pub fn is_post_facial_or_helper_bone(bone_name: &str) -> bool {
    bone_name.starts_with("FACIAL_")
        || bone_name.starts_with("FB_")
        || bone_name.starts_with("FACE_")
        || bone_name.starts_with("@role:face.")
        || bone_name.starts_with("MH_")
        || bone_name.starts_with("RB_")
        || bone_name.starts_with("AUX_")
}

/// Splits procedural bone matrix writes across passes so `FACIAL_*` and `MH_*` helper
/// bones are applied in `PostFacialAndHelper` and closed-loop procedural layers in
/// `PostBasePoseProcedural`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CrSkeletonWriteBatch {
    pub post_anim_pre_skinning: Vec<(u16, CrBoneMatrix3x4)>,
    pub post_base_pose_procedural: Vec<(u16, CrBoneMatrix3x4)>,
    pub post_facial_and_helper: Vec<(u16, CrBoneMatrix3x4)>,
}

impl CrSkeletonWriteBatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.post_anim_pre_skinning.is_empty()
            && self.post_base_pose_procedural.is_empty()
            && self.post_facial_and_helper.is_empty()
    }

    pub fn push(&mut self, bone_id: u16, bone_name: Option<&str>, matrix: CrBoneMatrix3x4) {
        if bone_name.is_some_and(is_post_facial_or_helper_bone) {
            self.post_facial_and_helper.push((bone_id, matrix));
        } else {
            self.post_anim_pre_skinning.push((bone_id, matrix));
        }
    }

    pub fn push_for_pass(
        &mut self,
        bone_id: u16,
        bone_name: Option<&str>,
        non_facial_pass: CrSkeletonPassOrder,
        matrix: CrBoneMatrix3x4,
    ) {
        if bone_name.is_some_and(is_post_facial_or_helper_bone) {
            self.post_facial_and_helper.push((bone_id, matrix));
        } else {
            match non_facial_pass {
                CrSkeletonPassOrder::PostAnimPreSkinning => {
                    self.post_anim_pre_skinning.push((bone_id, matrix));
                }
                CrSkeletonPassOrder::PostBasePoseProcedural => {
                    self.post_base_pose_procedural.push((bone_id, matrix));
                }
                CrSkeletonPassOrder::PostFacialAndHelper => {
                    self.post_facial_and_helper.push((bone_id, matrix));
                }
            }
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
            CrSkeletonPassOrder::PostBasePoseProcedural => &self.post_base_pose_procedural,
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

/// Maximum number of active actors tracked in [`PreIkActorPoseTable`].
pub const MAX_PRE_IK_SLOTS: usize = 16;
/// Maximum canonical bone transforms snapshotted per actor in [`PreIkActorPoseTable`].
pub const MAX_PRE_IK_BONES: usize = 96;
const SWIVEL_UNSET_BITS: u32 = u32::MAX;

/// Single canonical bone entry stored inside [`PreIkActorPoseSlot`] (`Copy`, zero `Drop`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PreIkBoneEntry {
    pub canon_id: u16,
    pub transform: TransformPod,
}

/// Lock-free atomic slot entry backing [`PreIkActorPoseSlot`] (zero `unsafe`, zero `Drop`).
#[derive(Debug, Default)]
pub struct AtomicPreIkBoneEntry {
    pub canon_id: AtomicU16,
    pub pos_bits: [AtomicU32; 3],
    pub rot_bits: [AtomicU32; 4],
}

impl AtomicPreIkBoneEntry {
    #[inline]
    fn store(&self, entry: PreIkBoneEntry) {
        self.canon_id.store(entry.canon_id, Ordering::Relaxed);
        for (dst, v) in self.pos_bits.iter().zip(entry.transform.position) {
            dst.store(v.to_bits(), Ordering::Relaxed);
        }
        for (dst, v) in self.rot_bits.iter().zip(entry.transform.rotation) {
            dst.store(v.to_bits(), Ordering::Relaxed);
        }
    }

    #[inline]
    fn load(&self) -> PreIkBoneEntry {
        PreIkBoneEntry {
            canon_id: self.canon_id.load(Ordering::Relaxed),
            transform: TransformPod {
                position: [
                    f32::from_bits(self.pos_bits[0].load(Ordering::Relaxed)),
                    f32::from_bits(self.pos_bits[1].load(Ordering::Relaxed)),
                    f32::from_bits(self.pos_bits[2].load(Ordering::Relaxed)),
                ],
                rotation: [
                    f32::from_bits(self.rot_bits[0].load(Ordering::Relaxed)),
                    f32::from_bits(self.rot_bits[1].load(Ordering::Relaxed)),
                    f32::from_bits(self.rot_bits[2].load(Ordering::Relaxed)),
                    f32::from_bits(self.rot_bits[3].load(Ordering::Relaxed)),
                ],
            },
        }
    }
}

/// Lock-free single-writer seqlock slot storing one actor's pre-IK canonical world bone
/// transforms plus latest solved arm swivel angles (`last_swivel_bits`).
#[derive(Debug)]
pub struct PreIkActorPoseSlot {
    pub seq: AtomicU64,
    pub cr_skeleton_ptr: AtomicUsize,
    pub tick: AtomicU64,
    pub bone_count: AtomicU16,
    pub last_swivel_bits: [AtomicU32; 4],
    pub entries: [AtomicPreIkBoneEntry; MAX_PRE_IK_BONES],
}

impl Default for PreIkActorPoseSlot {
    fn default() -> Self {
        Self {
            seq: AtomicU64::new(0),
            cr_skeleton_ptr: AtomicUsize::new(0),
            tick: AtomicU64::new(0),
            bone_count: AtomicU16::new(0),
            last_swivel_bits: [
                AtomicU32::new(SWIVEL_UNSET_BITS),
                AtomicU32::new(SWIVEL_UNSET_BITS),
                AtomicU32::new(SWIVEL_UNSET_BITS),
                AtomicU32::new(SWIVEL_UNSET_BITS),
            ],
            entries: core::array::from_fn(|_| AtomicPreIkBoneEntry::default()),
        }
    }
}

/// Zero-allocation, lock-free 16-slot seqlock table capturing canonical world bone transforms
/// immediately after `PostAnimPreSkinning` and before `PostBasePoseProcedural` / `PostFacialAndHelper` / IK.
#[derive(Debug, Default)]
pub struct PreIkActorPoseTable {
    slots: [PreIkActorPoseSlot; MAX_PRE_IK_SLOTS],
}

impl PreIkActorPoseTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_all(&self) {
        for slot in &self.slots {
            slot.cr_skeleton_ptr.store(0, Ordering::Release);
            slot.bone_count.store(0, Ordering::Release);
            slot.tick.store(0, Ordering::Release);
            for sb in &slot.last_swivel_bits {
                sb.store(SWIVEL_UNSET_BITS, Ordering::Release);
            }
        }
    }

    /// Clear any slot whose `cr_skeleton_ptr` no longer matches `expected_ptrs[slot_idx]`.
    pub fn reconcile_slots(&self, expected_ptrs: &[usize; MAX_PRE_IK_SLOTS]) {
        for (i, slot) in self.slots.iter().enumerate() {
            let expected = expected_ptrs[i];
            let cur = slot.cr_skeleton_ptr.load(Ordering::Acquire);
            if expected == 0 || cur != expected {
                slot.cr_skeleton_ptr.store(expected, Ordering::Release);
                slot.bone_count.store(0, Ordering::Release);
                slot.tick.store(0, Ordering::Release);
                for sb in &slot.last_swivel_bits {
                    sb.store(SWIVEL_UNSET_BITS, Ordering::Release);
                }
            }
        }
    }

    /// Zero-allocation seqlock write executed on the worker thread (safe inside `seh::try_seh`:
    /// zero heap allocations, zero blocking locks, zero `Drop` locals).
    pub fn write_slot(
        &self,
        slot_idx: usize,
        cr_skeleton_ptr: usize,
        tick: u64,
        sample_bones: &[(u16, u16, [f32; 4])],
        object_transforms: &[RageTransformV],
        parent_matrix: &RageMat34V,
    ) -> bool {
        let Some(slot) = self.slots.get(slot_idx) else {
            return false;
        };
        if cr_skeleton_ptr == 0 || sample_bones.is_empty() || !rage_mat34v_is_valid(parent_matrix) {
            return false;
        }
        let seq = slot.seq.load(Ordering::Acquire);
        if (seq & 1) != 0 {
            return false;
        }
        if slot
            .seq
            .compare_exchange(seq, seq.wrapping_add(1), Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }

        let pm_q = parent_matrix
            .to_bone_matrix_3x4()
            .to_transform_pod()
            .rotation_quat();
        let canon_root_q = (pm_q * Quat::from_rotation_z(core::f32::consts::PI)).normalize();

        let mut written = 0usize;
        for &(canon_id, live_idx, live_rest_obj_arr) in sample_bones.iter().take(MAX_PRE_IK_BONES) {
            let idx = live_idx as usize;
            if idx >= object_transforms.len() {
                continue;
            }
            let tf = &object_transforms[idx];
            let ox = tf.translation[0];
            let oy = tf.translation[1];
            let oz = tf.translation[2];
            let wx = parent_matrix.right[0] * ox
                + parent_matrix.forward[0] * oy
                + parent_matrix.up[0] * oz
                + parent_matrix.pos[0];
            let wy = parent_matrix.right[1] * ox
                + parent_matrix.forward[1] * oy
                + parent_matrix.up[1] * oz
                + parent_matrix.pos[1];
            let wz = parent_matrix.right[2] * ox
                + parent_matrix.forward[2] * oy
                + parent_matrix.up[2] * oz
                + parent_matrix.pos[2];
            if wx.is_finite() && wy.is_finite() && wz.is_finite() {
                let wq = live_object_rot_to_canonical_world_rot(
                    tf.rotation_quat(),
                    live_rest_obj_arr,
                    canon_root_q,
                );
                slot.entries[written].store(PreIkBoneEntry {
                    canon_id,
                    transform: TransformPod::from_glam(Vec3::new(wx, wy, wz), wq),
                });
                written += 1;
            }
        }

        slot.cr_skeleton_ptr.store(cr_skeleton_ptr, Ordering::Release);
        slot.tick.store(tick, Ordering::Release);
        slot.bone_count.store(written as u16, Ordering::Release);
        core::sync::atomic::fence(Ordering::Release);
        slot.seq.store(seq.wrapping_add(2), Ordering::Release);
        written > 0
    }

    /// Lock-free seqlock read matching `cr_skeleton_ptr`, returning `Some(tick)` and filling `out`.
    pub fn read_by_skeleton_ptr(
        &self,
        cr_skeleton_ptr: usize,
        out: &mut Vec<(u16, TransformPod)>,
    ) -> Option<u64> {
        if cr_skeleton_ptr == 0 {
            return None;
        }
        for slot in &self.slots {
            if slot.cr_skeleton_ptr.load(Ordering::Acquire) != cr_skeleton_ptr {
                continue;
            }
            for _ in 0..4 {
                let s1 = slot.seq.load(Ordering::Acquire);
                if (s1 & 1) != 0 {
                    core::hint::spin_loop();
                    continue;
                }
                if slot.cr_skeleton_ptr.load(Ordering::Acquire) != cr_skeleton_ptr {
                    break;
                }
                let count =
                    (slot.bone_count.load(Ordering::Acquire) as usize).min(MAX_PRE_IK_BONES);
                if count == 0 {
                    break;
                }
                let tick = slot.tick.load(Ordering::Acquire);
                let mut local_buf = [PreIkBoneEntry::default(); MAX_PRE_IK_BONES];
                for (dst, src) in local_buf[..count].iter_mut().zip(&slot.entries[..count]) {
                    *dst = src.load();
                }
                core::sync::atomic::fence(Ordering::Acquire);
                let s2 = slot.seq.load(Ordering::Acquire);
                if s1 == s2 {
                    out.clear();
                    out.reserve(count);
                    for entry in &local_buf[..count] {
                        out.push((entry.canon_id, entry.transform));
                    }
                    return Some(tick);
                }
            }
        }
        None
    }

    /// Zero-allocation atomic update of solved arm swivel angles (rad) for `cr_skeleton_ptr`.
    pub fn record_swivels(&self, cr_skeleton_ptr: usize, swivels: &[f32; 4]) {
        if cr_skeleton_ptr == 0 {
            return;
        }
        for slot in &self.slots {
            if slot.cr_skeleton_ptr.load(Ordering::Acquire) == cr_skeleton_ptr {
                for (i, &psi) in swivels.iter().enumerate() {
                    if psi.is_finite() {
                        slot.last_swivel_bits[i].store(psi.to_bits(), Ordering::Release);
                    }
                }
                break;
            }
        }
    }

    /// Read the latest persisted elbow swivel angle (rad) for `(cr_skeleton_ptr, limb_slot)`.
    pub fn read_swivel(&self, cr_skeleton_ptr: usize, limb_slot: usize) -> Option<f32> {
        if cr_skeleton_ptr == 0 || limb_slot >= 4 {
            return None;
        }
        for slot in &self.slots {
            if slot.cr_skeleton_ptr.load(Ordering::Acquire) == cr_skeleton_ptr {
                let bits = slot.last_swivel_bits[limb_slot].load(Ordering::Acquire);
                if bits == SWIVEL_UNSET_BITS {
                    return None;
                }
                let val = f32::from_bits(bits);
                return val.is_finite().then_some(val);
            }
        }
        None
    }
}

/// Per-actor bone override batch queued for application inside `crSkeleton::Update`.
///
/// Keyed by both logical `actor` handle and live `(cr_skeleton_ptr, expected_bone_count)` so the
/// worker-thread `crSkeleton::Update` hook matches the exact live skeleton instance without
/// calling into script-fiber handle tables.
#[derive(Debug, Clone, PartialEq)]
pub struct CrActorSkeletonOverride {
    pub actor: EntityHandle,
    pub cr_skeleton_ptr: usize,
    pub expected_bone_count: u16,
    pub skel_scale: f32,
    /// `true` when an `Override` Backlot layer drives the actor's root/pelvis, allowing Stage 1
    /// pre-expression injection to zero RAGE mover tracks (`5`/`6`) so vanilla locomotion deltas
    /// do not fight Backlot alignment.
    pub owns_full_body_root: bool,
    /// Slot index in [`PreIkActorPoseTable`] (`u8::MAX` if unassigned).
    pub pre_ik_slot_idx: u8,
    /// Pre-copied list of `(canon_id, live_idx, live_rest_obj_rot)` up to `MAX_PRE_IK_BONES` (96).
    pub canonical_sample_bones: Vec<(u16, u16, [f32; 4])>,
    pub batch: CrSkeletonWriteBatch,
    pub resolved_layers: Vec<ResolvedPoseLayer>,
    pub self_collision: SelfCollisionArmIndices,
    /// Live Stage-2 2-bone IK pins indexed by `LimbSlot as usize`.
    pub live_ik_pins: [Option<LiveTwoBoneIkPin>; 4],
    /// Live Stage-2 6-DoF limb effectors indexed by `LimbSlot as usize`.
    pub live_six_dof_effectors: [Option<LiveSixDofEffector>; 4],
    /// Live Stage-2 6-DoF axial effectors (`0 = Head`, `1 = Pelvis`, `2 = Spine`).
    pub live_axial_effectors: [Option<LiveAxialEffector>; 3],
    /// Live Stage-2 world-space pelvis offset `(delta_world, weight)`.
    pub live_pelvis_offset_world: Option<([f32; 3], f32)>,
    /// Composite bone index receiving `live_pelvis_offset_world`.
    pub pelvis_bone_idx: u16,
    /// Composite parent bone index of `pelvis_bone_idx` (`-1` for `SKEL_ROOT`).
    pub pelvis_parent_idx: i16,
}

impl Default for CrActorSkeletonOverride {
    fn default() -> Self {
        Self {
            actor: EntityHandle::default(),
            cr_skeleton_ptr: 0,
            expected_bone_count: 0,
            skel_scale: 0.0,
            owns_full_body_root: false,
            pre_ik_slot_idx: u8::MAX,
            canonical_sample_bones: Vec::new(),
            batch: CrSkeletonWriteBatch::default(),
            resolved_layers: Vec::new(),
            self_collision: SelfCollisionArmIndices::default(),
            live_ik_pins: [None; 4],
            live_six_dof_effectors: [None; 4],
            live_axial_effectors: [None; 3],
            live_pelvis_offset_world: None,
            pelvis_bone_idx: 0,
            pelvis_parent_idx: 0,
        }
    }
}

/// Snapshot of all procedural skeleton bone overrides published for one simulation tick.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CrSkeletonFrame {
    pub tick: u64,
    pub actors: Vec<CrActorSkeletonOverride>,
}

/// Summary returned by [`CrSkeletonSnapshotGuard::apply_stage2_for_transform_v_skeleton`] and
/// [`CrSkeletonSnapshotGuard::apply_stage2_pre_skin_for_transform_v_skeleton`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stage2SkeletonApplyResult {
    pub matched: bool,
    pub pre_expr_ran: bool,
    pub pre_skin_written: usize,
    pub post_base_pose_written: usize,
    pub post_facial_written: usize,
    pub self_collision: Option<SelfCollisionArmIndices>,
}

impl Stage2SkeletonApplyResult {
    #[inline]
    pub fn total_written(&self) -> usize {
        self.pre_skin_written + self.post_base_pose_written + self.post_facial_written
    }
}

/// Compute a 2-bit bloom filter mask for a `crSkeleton*` pointer (`16`-byte aligned heap pointer).
#[inline]
fn skeleton_ptr_bloom_mask(ptr: usize) -> u64 {
    if ptr == 0 {
        return 0;
    }
    let mixed = (ptr as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let b1 = ((mixed >> 58) & 63) as u32;
    let b2 = ((mixed >> 26) & 63) as u32;
    (1u64 << b1) | (1u64 << b2)
}

/// Per-actor lock-free atomic execution state coordinating Stage 1 pre-expression `crFrame`
/// injection and Stage 2 post-pose `crSkeleton` fallback + `PostBasePoseProcedural` + `PostFacialAndHelper` writes.
#[derive(Debug, Default)]
struct ActorSlotExecState {
    fit: Option<std::sync::Arc<FitReceipt>>,
    additive_applied_tick: AtomicU64,
    post_base_pose_additive_tick: AtomicU64,
    post_facial_additive_tick: AtomicU64,
    pelvis_offset_applied_tick: AtomicU64,
    pre_expr_additive_applied_tick: AtomicU64,
    pre_expr_gen: AtomicU64,
    pre_expr_last_buf_ptr: AtomicUsize,
    pre_expr_all_covered: AtomicBool,
    pre_expr_rot_mask: [AtomicU64; STAGE1_BONE_MASK_WORDS],
    pre_expr_trans_mask: [AtomicU64; STAGE1_BONE_MASK_WORDS],
}

/// One allocation per accepted fit, shared across frame publications. Pinned old frames
/// can only report against their own generation. Epoch changes also revoke old reports.
#[derive(Debug)]
pub(crate) struct FitReceipt {
    binding: crate::cr_skeleton_hook::SkeletonIdentity,
    layer_id: u64,
    retired: AtomicBool,
    epoch_plus_one: AtomicU64,
}

impl FitReceipt {
    pub(crate) fn new(binding: crate::cr_skeleton_hook::SkeletonIdentity, layer_id: u64) -> Self {
        Self {
            binding,
            layer_id,
            retired: AtomicBool::new(false),
            epoch_plus_one: AtomicU64::new(0),
        }
    }

    pub(crate) fn confirmed(
        &self,
        binding: Option<crate::cr_skeleton_hook::SkeletonIdentity>,
        queue: &CrSkeletonWriteQueue,
    ) -> bool {
        binding == Some(self.binding)
            && !self.retired.load(Ordering::Acquire)
            && self.epoch_plus_one.load(Ordering::Acquire)
                == queue.write_epoch.load(Ordering::Acquire).wrapping_add(1)
    }

    pub(crate) fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }

    fn accepts(&self, skeleton: usize, count: u32, locals: &[RageTransformV]) -> bool {
        !self.retired.load(Ordering::Acquire)
            && self.binding.skeleton == skeleton
            && self.binding.transforms == locals.as_ptr() as usize
            && self.binding.count == count
            && count as usize == locals.len()
    }

    fn verify(&self, entry: &CrActorSkeletonOverride, locals: &[RageTransformV], epoch: u64) {
        // The publisher has already validated five distinct indices and bounded scales.
        // Check final values after all pre-skin layers, including overlapping scene work.
        if entry.resolved_layers.iter().any(|layer| {
            layer.layer_id == self.layer_id
                && layer.pass == CrSkeletonPassOrder::PostAnimPreSkinning
                && layer.mode == PoseLayerMode::Override
                && layer.weight == 1.0
                && layer.writes.len() == 5
                && layer.writes.iter().all(|w| {
                    w.weight == 1.0
                        && w.local_scale.is_some_and(|scale| {
                            locals
                                .get(usize::from(w.bone_index))
                                .is_some_and(|tf| tf.scale[..3] == scale)
                        })
                })
        }) {
            self.epoch_plus_one
                .store(epoch.wrapping_add(1), Ordering::Release);
        }
    }
}

impl ActorSlotExecState {
    fn reset_mut(&mut self) {
        *self.additive_applied_tick.get_mut() = 0;
        *self.post_base_pose_additive_tick.get_mut() = 0;
        *self.post_facial_additive_tick.get_mut() = 0;
        *self.pelvis_offset_applied_tick.get_mut() = 0;
        *self.pre_expr_additive_applied_tick.get_mut() = 0;
        *self.pre_expr_gen.get_mut() = 0;
        *self.pre_expr_last_buf_ptr.get_mut() = 0;
        *self.pre_expr_all_covered.get_mut() = false;
        for w in 0..STAGE1_BONE_MASK_WORDS {
            *self.pre_expr_rot_mask[w].get_mut() = 0;
            *self.pre_expr_trans_mask[w].get_mut() = 0;
        }
    }
}

/// Internal per-slot storage inside [`CrSkeletonWriteQueue`]'s SPMC snapshot ring.
///
/// Pairing each actor entry with its own [`ActorSlotExecState`] eliminates cross-actor additive
/// skipping and coordinates Stage 1 (`crFrame`) -> Stage 2 (`crSkeleton`) handoff with zero locks.
#[derive(Debug, Default)]
struct CrSkeletonFrameSlot {
    write_epoch: u64,
    frame: CrSkeletonFrame,
    actor_exec_states: Vec<ActorSlotExecState>,
}

/// Number of wait-free SPMC snapshot ring slots for [`CrSkeletonWriteQueue`] (`> 8` concurrent
/// `sysTaskManager` animation workers + active slot, guaranteeing O(1) wait-free publication).
const CR_SKELETON_SPMC_SLOTS: usize = 12;

/// RAII snapshot guard pinning one slot of [`CrSkeletonWriteQueue`]'s wait-free SPMC ring.
///
/// Always acquire and drop this guard **outside** `seh::try_seh`; then invoke
/// [`Self::apply_pre_expression_cr_frame`], [`Self::apply_stage2_pre_skin_for_transform_v_skeleton`],
/// [`Self::record_pre_ik_pose`], [`Self::apply_stage2_post_base_and_facial_for_transform_v_skeleton`],
/// or [`Self::apply_for_transform_v_skeleton`] inside `seh::try_seh` with zero `Drop` locals inside
/// the SEH block.
#[derive(Debug)]
pub struct CrSkeletonSnapshotGuard<'a> {
    guard: SpmcReadGuard<'a, CrSkeletonFrameSlot, CR_SKELETON_SPMC_SLOTS>,
    pre_ik_poses: &'a PreIkActorPoseTable,
    write_epoch: &'a AtomicU64,
}

impl CrSkeletonSnapshotGuard<'_> {
    #[inline]
    pub fn frame(&self) -> &CrSkeletonFrame {
        &self.guard.frame
    }

    /// Stage 1 pre-expression `crFrame::m_Buffer` injection for `cr_skeleton_ptr` (zero
    /// allocations, zero locks, zero `Drop` locals; safe inside `seh::try_seh`).
    #[allow(clippy::too_many_arguments)]
    pub fn apply_pre_expression_cr_frame(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        layout: &CrFrameLayoutSpec,
        frame_buffer: &mut [u8],
        pose_entries: Option<&[u8]>,
        dofs_bytes: Option<&[u8]>,
        num_dofs: usize,
    ) -> (bool, CrFrameInjectionResult) {
        let slot = &*self.guard;
        let frame = &slot.frame;
        let pre_expr_gen = frame.tick.max(1);
        let mut matched = false;
        let mut agg = CrFrameInjectionResult::default();

        for (idx, entry) in frame.actors.iter().enumerate() {
            if entry.cr_skeleton_ptr != cr_skeleton_ptr
                || slot.write_epoch != self.write_epoch.load(Ordering::Acquire)
            {
                continue;
            }
            if entry.expected_bone_count != 0 && u32::from(entry.expected_bone_count) != total_bones
            {
                continue;
            }
            matched = true;

            // Epic #34 Phase 2 Stage-1 multi-task fix: RDR2 executes up to ~6 `crmtNodeExpressions`
            // tasks per actor per frame (facial, holster/cloth, and main body `.yed`). Never let an
            // early 0-write or partial sub-task lock out subsequent expression tasks on the same tick!
            let buf_ptr = frame_buffer.as_ptr() as usize;
            let mut same_gen_already_seen = false;
            let mut same_buf_as_prev = false;
            let mut prev_rot_mask = [0u64; STAGE1_BONE_MASK_WORDS];
            let mut prev_trans_mask = [0u64; STAGE1_BONE_MASK_WORDS];
            if let Some(state) = slot.actor_exec_states.get(idx) {
                if state.pre_expr_gen.load(Ordering::Acquire) == pre_expr_gen {
                    same_gen_already_seen = true;
                    same_buf_as_prev =
                        state.pre_expr_last_buf_ptr.load(Ordering::Relaxed) == buf_ptr;
                    if same_buf_as_prev && state.pre_expr_all_covered.load(Ordering::Acquire) {
                        continue;
                    }
                    if same_buf_as_prev {
                        for w in 0..STAGE1_BONE_MASK_WORDS {
                            prev_rot_mask[w] = state.pre_expr_rot_mask[w].load(Ordering::Relaxed);
                            prev_trans_mask[w] =
                                state.pre_expr_trans_mask[w].load(Ordering::Relaxed);
                        }
                    }
                }
            }

            let has_pre_expr_additive = entry.resolved_layers.iter().any(|l| {
                l.pass == CrSkeletonPassOrder::PostAnimPreSkinning
                    && l.mode == PoseLayerMode::Additive
            });
            let already_applied_pre_expr_additive = if has_pre_expr_additive {
                slot.actor_exec_states.get(idx).is_some_and(|st| {
                    st.pre_expr_additive_applied_tick.load(Ordering::Acquire) == pre_expr_gen
                })
            } else {
                false
            };

            let mut rot_mask = [0u64; STAGE1_BONE_MASK_WORDS];
            let mut trans_mask = [0u64; STAGE1_BONE_MASK_WORDS];
            let res = apply_resolved_pose_layers_to_cr_frame_buffer_with_skip(
                &entry.resolved_layers,
                entry.skel_scale,
                already_applied_pre_expr_additive,
                entry.owns_full_body_root,
                layout,
                frame_buffer,
                pose_entries,
                dofs_bytes,
                num_dofs,
                same_buf_as_prev.then_some(&prev_rot_mask),
                same_buf_as_prev.then_some(&prev_trans_mask),
                &mut rot_mask,
                &mut trans_mask,
            );

            if let Some(state) = slot.actor_exec_states.get(idx) {
                if res.dofs_written > 0
                    || res.mover_tracks_zeroed > 0
                    || already_applied_pre_expr_additive
                {
                    if has_pre_expr_additive && !already_applied_pre_expr_additive {
                        state
                            .pre_expr_additive_applied_tick
                            .store(pre_expr_gen, Ordering::Release);
                    }
                    if same_gen_already_seen || already_applied_pre_expr_additive {
                        for w in 0..STAGE1_BONE_MASK_WORDS {
                            state.pre_expr_rot_mask[w].fetch_or(rot_mask[w], Ordering::Relaxed);
                            state.pre_expr_trans_mask[w]
                                .fetch_or(trans_mask[w], Ordering::Relaxed);
                        }
                        if res.all_pre_skin_covered {
                            state.pre_expr_all_covered.store(true, Ordering::Release);
                        } else if res.bone_writes_fallback > 0 {
                            state.pre_expr_all_covered.store(false, Ordering::Relaxed);
                        }
                    } else {
                        for w in 0..STAGE1_BONE_MASK_WORDS {
                            state.pre_expr_rot_mask[w].store(rot_mask[w], Ordering::Relaxed);
                            state.pre_expr_trans_mask[w].store(trans_mask[w], Ordering::Relaxed);
                        }
                        state
                            .pre_expr_all_covered
                            .store(res.all_pre_skin_covered, Ordering::Release);
                    }
                    state.pre_expr_last_buf_ptr.store(buf_ptr, Ordering::Relaxed);
                    state.pre_expr_gen.store(pre_expr_gen, Ordering::Release);
                }
            }

            agg.dofs_written += res.dofs_written;
            agg.bone_writes_complete += res.bone_writes_complete;
            agg.bone_writes_fallback += res.bone_writes_fallback;
            agg.mover_tracks_zeroed += res.mover_tracks_zeroed;
            agg.all_pre_skin_covered = res.all_pre_skin_covered;
        }

        (matched, agg)
    }

    /// Stage 2 pass-A: apply ONLY `PostAnimPreSkinning` Stage-2 fallback for `cr_skeleton_ptr`
    /// (zero allocations, zero locks, zero `Drop` locals; safe inside `seh::try_seh`).
    ///
    /// Skips redundant `PostAnimPreSkinning` writes already covered in Stage 1 while letting
    /// missing DOFs and `local_scale` fall through cleanly before the pre-IK base-pose snapshot.
    pub fn apply_stage2_pre_skin_for_transform_v_skeleton(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        is_fresh_pose: bool,
        local_transforms: &mut [RageTransformV],
    ) -> Stage2SkeletonApplyResult {
        let slot = &*self.guard;
        let frame = &slot.frame;
        let pre_expr_gen = frame.tick.max(1);
        let mut out = Stage2SkeletonApplyResult::default();

        for (idx, entry) in frame.actors.iter().enumerate() {
            if entry.cr_skeleton_ptr != cr_skeleton_ptr
                || slot.write_epoch != self.write_epoch.load(Ordering::Acquire)
            {
                continue;
            }
            let fit = slot
                .actor_exec_states
                .get(idx)
                .and_then(|st| st.fit.as_deref());
            if let Some(receipt) = fit {
                // Clear before touching game memory so a skipped pass or fault cannot confirm.
                receipt.epoch_plus_one.store(0, Ordering::Release);
                if !receipt.accepts(cr_skeleton_ptr, total_bones, local_transforms) {
                    continue;
                }
            }
            if entry.expected_bone_count != 0 && u32::from(entry.expected_bone_count) != total_bones
            {
                continue;
            }
            out.matched = true;
            if entry.self_collision.enabled {
                out.self_collision = Some(entry.self_collision);
            }

            let (pre_expr_ran, all_covered, rot_mask, trans_mask) =
                if let Some(state) = slot.actor_exec_states.get(idx) {
                    let prev_gen = state.pre_expr_gen.swap(0, Ordering::AcqRel);
                    if prev_gen == pre_expr_gen {
                        let all_cov = state.pre_expr_all_covered.load(Ordering::Acquire);
                        let mut rm = [0u64; STAGE1_BONE_MASK_WORDS];
                        let mut tm = [0u64; STAGE1_BONE_MASK_WORDS];
                        for w in 0..STAGE1_BONE_MASK_WORDS {
                            rm[w] = state.pre_expr_rot_mask[w].load(Ordering::Relaxed);
                            tm[w] = state.pre_expr_trans_mask[w].load(Ordering::Relaxed);
                        }
                        (true, all_cov, rm, tm)
                    } else {
                        (
                            false,
                            false,
                            [0u64; STAGE1_BONE_MASK_WORDS],
                            [0u64; STAGE1_BONE_MASK_WORDS],
                        )
                    }
                } else {
                    (
                        false,
                        false,
                        [0u64; STAGE1_BONE_MASK_WORDS],
                        [0u64; STAGE1_BONE_MASK_WORDS],
                    )
                };

            if pre_expr_ran {
                out.pre_expr_ran = true;
            }

            if !(pre_expr_ran && all_covered) {
                let already_applied_pre_additive = if is_fresh_pose || frame.tick == 0 {
                    false
                } else if entry.resolved_layers.iter().any(|l| {
                    l.pass == CrSkeletonPassOrder::PostAnimPreSkinning
                        && l.mode == PoseLayerMode::Additive
                }) {
                    slot.actor_exec_states.get(idx).is_some_and(|st| {
                        st.additive_applied_tick.swap(frame.tick, Ordering::AcqRel) == frame.tick
                    })
                } else {
                    false
                };

                out.pre_skin_written += apply_resolved_pose_layers_to_transform_v_with_skip_mask(
                    &entry.resolved_layers,
                    CrSkeletonPassOrder::PostAnimPreSkinning,
                    entry.skel_scale,
                    already_applied_pre_additive,
                    if pre_expr_ran { Some(&rot_mask) } else { None },
                    if pre_expr_ran { Some(&trans_mask) } else { None },
                    local_transforms,
                );
                if let Some(receipt) = fit {
                    receipt.verify(entry, local_transforms, slot.write_epoch);
                }
            }
        }

        out
    }

    /// Zero-allocation seqlock snapshot of pre-IK canonical world transforms (`object_transforms`
    /// and `parent_matrix`) into [`PreIkActorPoseTable`] for `cr_skeleton_ptr` (safe inside
    /// `seh::try_seh`: zero heap allocations, zero blocking locks, zero `Drop` locals).
    pub fn record_pre_ik_pose(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        object_transforms: &[RageTransformV],
        parent_matrix: &RageMat34V,
    ) -> bool {
        let slot = &*self.guard;
        let frame = &slot.frame;
        if !rage_mat34v_is_valid(parent_matrix) {
            return false;
        }
        for entry in &frame.actors {
            if entry.cr_skeleton_ptr != cr_skeleton_ptr
                || slot.write_epoch != self.write_epoch.load(Ordering::Acquire)
            {
                continue;
            }
            if entry.expected_bone_count != 0 && u32::from(entry.expected_bone_count) != total_bones
            {
                continue;
            }
            let slot_idx = entry.pre_ik_slot_idx as usize;
            if slot_idx >= MAX_PRE_IK_SLOTS || entry.canonical_sample_bones.is_empty() {
                return false;
            }
            return self.pre_ik_poses.write_slot(
                slot_idx,
                cr_skeleton_ptr,
                frame.tick,
                &entry.canonical_sample_bones,
                object_transforms,
                parent_matrix,
            );
        }
        false
    }

    /// Stage 2 pass-B: apply `PostBasePoseProcedural` and `PostFacialAndHelper` layers for
    /// `cr_skeleton_ptr` (zero allocations, zero locks, zero `Drop` locals; safe inside `seh::try_seh`).
    ///
    /// Returns `(post_base_pose_written, post_facial_written)`.
    pub fn apply_stage2_post_base_and_facial_for_transform_v_skeleton(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        is_fresh_pose: bool,
        local_transforms: &mut [RageTransformV],
    ) -> (usize, usize) {
        let slot = &*self.guard;
        let frame = &slot.frame;
        let mut post_base_written = 0usize;
        let mut post_facial_written = 0usize;

        for (idx, entry) in frame.actors.iter().enumerate() {
            if entry.cr_skeleton_ptr != cr_skeleton_ptr
                || slot.write_epoch != self.write_epoch.load(Ordering::Acquire)
            {
                continue;
            }
            if slot.actor_exec_states.get(idx)
                .and_then(|st| st.fit.as_deref())
                .is_some_and(|fit| !fit.accepts(cr_skeleton_ptr, total_bones, local_transforms))
            {
                continue;
            }
            if entry.expected_bone_count != 0 && u32::from(entry.expected_bone_count) != total_bones
            {
                continue;
            }

            let has_post_base = entry
                .resolved_layers
                .iter()
                .any(|l| l.pass == CrSkeletonPassOrder::PostBasePoseProcedural);
            if has_post_base {
                let already_applied_post_base_additive = if is_fresh_pose || frame.tick == 0 {
                    false
                } else if entry.resolved_layers.iter().any(|l| {
                    l.pass == CrSkeletonPassOrder::PostBasePoseProcedural
                        && l.mode == PoseLayerMode::Additive
                }) {
                    slot.actor_exec_states.get(idx).is_some_and(|st| {
                        st.post_base_pose_additive_tick
                            .swap(frame.tick, Ordering::AcqRel)
                            == frame.tick
                    })
                } else {
                    false
                };

                post_base_written += apply_resolved_pose_layers_to_transform_v(
                    &entry.resolved_layers,
                    CrSkeletonPassOrder::PostBasePoseProcedural,
                    entry.skel_scale,
                    already_applied_post_base_additive,
                    local_transforms,
                );
            }

            let has_post_facial = entry
                .resolved_layers
                .iter()
                .any(|l| l.pass == CrSkeletonPassOrder::PostFacialAndHelper);
            if has_post_facial {
                let already_applied_facial_additive = if is_fresh_pose || frame.tick == 0 {
                    false
                } else if entry.resolved_layers.iter().any(|l| {
                    l.pass == CrSkeletonPassOrder::PostFacialAndHelper
                        && l.mode == PoseLayerMode::Additive
                }) {
                    slot.actor_exec_states.get(idx).is_some_and(|st| {
                        st.post_facial_additive_tick
                            .swap(frame.tick, Ordering::AcqRel)
                            == frame.tick
                    })
                } else {
                    false
                };

                post_facial_written += apply_resolved_pose_layers_to_transform_v(
                    &entry.resolved_layers,
                    CrSkeletonPassOrder::PostFacialAndHelper,
                    entry.skel_scale,
                    already_applied_facial_additive,
                    local_transforms,
                );
            }
        }

        (post_base_written, post_facial_written)
    }

    /// Stage 2 post-pose/post-expression `crSkeleton` application for `cr_skeleton_ptr` (zero
    /// allocations, zero locks, zero `Drop` locals; safe inside `seh::try_seh`).
    ///
    /// Executes `PostAnimPreSkinning` fallback, `PostBasePoseProcedural`, and `PostFacialAndHelper`.
    pub fn apply_stage2_for_transform_v_skeleton(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        is_fresh_pose: bool,
        local_transforms: &mut [RageTransformV],
    ) -> Stage2SkeletonApplyResult {
        let mut out = self.apply_stage2_pre_skin_for_transform_v_skeleton(
            cr_skeleton_ptr,
            total_bones,
            is_fresh_pose,
            local_transforms,
        );
        if out.matched {
            let (post_base, post_facial) = self
                .apply_stage2_post_base_and_facial_for_transform_v_skeleton(
                    cr_skeleton_ptr,
                    total_bones,
                    is_fresh_pose,
                    local_transforms,
                );
            out.post_base_pose_written = post_base;
            out.post_facial_written = post_facial;
        }
        out
    }

    /// Apply pre-resolved [`ResolvedPoseLayer`]s for `cr_skeleton_ptr` directly into
    /// `local_transforms` with zero allocations, zero locks, and zero `Drop` locals.
    ///
    /// Safe to execute inside `seh::try_seh` as long as `self` was acquired outside `seh::try_seh`.
    pub fn apply_for_transform_v_skeleton(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        pass: CrSkeletonPassOrder,
        is_fresh_pose: bool,
        local_transforms: &mut [RageTransformV],
    ) -> (bool, usize, Option<SelfCollisionArmIndices>) {
        let slot = &*self.guard;
        let frame = &slot.frame;
        let mut matched = false;
        let mut written = 0usize;
        let mut self_col: Option<SelfCollisionArmIndices> = None;

        for (idx, entry) in frame.actors.iter().enumerate() {
            if entry.cr_skeleton_ptr != cr_skeleton_ptr
                || slot.write_epoch != self.write_epoch.load(Ordering::Acquire)
            {
                continue;
            }
            if slot.actor_exec_states.get(idx)
                .and_then(|st| st.fit.as_deref())
                .is_some_and(|fit| !fit.accepts(cr_skeleton_ptr, total_bones, local_transforms))
            {
                continue;
            }
            if entry.expected_bone_count != 0 && u32::from(entry.expected_bone_count) != total_bones
            {
                continue;
            }
            matched = true;
            if entry.self_collision.enabled {
                self_col = Some(entry.self_collision);
            }

            // Only touch per-actor atomic tick tracking when `!is_fresh_pose` and the actor has
            // additive layers — avoids cache-line ping-pong on every `FastPoseAndUpdate` call and
            // prevents Actor A from skipping Actor B's additive pose on the same tick.
            let already_applied_additive = if is_fresh_pose || frame.tick == 0 {
                false
            } else if entry
                .resolved_layers
                .iter()
                .any(|l| l.pass == pass && l.mode == PoseLayerMode::Additive)
            {
                if let Some(state) = slot.actor_exec_states.get(idx) {
                    let atom = match pass {
                        CrSkeletonPassOrder::PostAnimPreSkinning => &state.additive_applied_tick,
                        CrSkeletonPassOrder::PostBasePoseProcedural => {
                            &state.post_base_pose_additive_tick
                        }
                        CrSkeletonPassOrder::PostFacialAndHelper => {
                            &state.post_facial_additive_tick
                        }
                    };
                    let prev_tick = atom.swap(frame.tick, Ordering::AcqRel);
                    prev_tick == frame.tick
                } else {
                    false
                }
            } else {
                false
            };

            written += apply_resolved_pose_layers_to_transform_v(
                &entry.resolved_layers,
                pass,
                entry.skel_scale,
                already_applied_additive,
                local_transforms,
            );
        }

        (matched, written, self_col)
    }

    /// Zero-allocation lookup of live Stage-2 2-bone IK pins and pelvis offset for
    /// `cr_skeleton_ptr` (zero heap allocations, zero `Drop` locals; safe to invoke while
    /// `self` is pinned outside `seh::try_seh`).
    ///
    /// Returns `Some((live_ik_pins, live_pelvis_offset_world, pelvis_bone_idx, pelvis_parent_idx))`
    /// when the matched actor has at least one active IK pin or pelvis offset. When
    /// `!is_fresh_pose` (fallback `crSkeleton::Update`), per-actor atomic tick tracking prevents
    /// double-adding `live_pelvis_offset_world` across secondary updates within the same tick.
    pub fn live_ik_and_pelvis_for_skeleton(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        is_fresh_pose: bool,
    ) -> Option<LiveIkPelvisSnapshot> {
        let slot = &*self.guard;
        let frame = &slot.frame;
        for (idx, entry) in frame.actors.iter().enumerate() {
            if entry.cr_skeleton_ptr != cr_skeleton_ptr
                || slot.write_epoch != self.write_epoch.load(Ordering::Acquire)
            {
                continue;
            }
            if entry.expected_bone_count != 0 && u32::from(entry.expected_bone_count) != total_bones
            {
                continue;
            }
            let has_pins = entry
                .live_ik_pins
                .iter()
                .any(|p| p.is_some_and(|pin| pin.weight.is_finite() && pin.weight > 1e-4));
            let has_effectors = entry.live_six_dof_effectors.iter().any(|e| {
                e.is_some_and(|eff| {
                    (eff.position_weight.is_finite() && eff.position_weight > 1e-4)
                        || (eff.orientation_weight.is_finite() && eff.orientation_weight > 1e-4)
                })
            });
            let mut pelvis_opt = entry
                .live_pelvis_offset_world
                .filter(|(_, w)| w.is_finite() && *w > 1e-4);
            if pelvis_opt.is_some() && !is_fresh_pose && frame.tick != 0 {
                if let Some(state) = slot.actor_exec_states.get(idx) {
                    if state
                        .pelvis_offset_applied_tick
                        .swap(frame.tick, Ordering::AcqRel)
                        == frame.tick
                    {
                        pelvis_opt = None;
                    }
                }
            }
            if has_pins || has_effectors || pelvis_opt.is_some() {
                return Some((
                    entry.live_ik_pins,
                    entry.live_six_dof_effectors,
                    pelvis_opt,
                    entry.pelvis_bone_idx,
                    entry.pelvis_parent_idx,
                ));
            }
        }
        None
    }

    /// Extract active non-limb Stage-2 axial 6-DoF effectors (`Head`/`Pelvis`/`Spine`) for
    /// `cr_skeleton_ptr`.
    pub fn live_axial_effectors_for_skeleton(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
    ) -> Option<[Option<LiveAxialEffector>; 3]> {
        let slot = &*self.guard;
        for entry in &slot.frame.actors {
            if entry.cr_skeleton_ptr != cr_skeleton_ptr
                || slot.write_epoch != self.write_epoch.load(Ordering::Acquire)
            {
                continue;
            }
            if entry.expected_bone_count != 0 && u32::from(entry.expected_bone_count) != total_bones
            {
                continue;
            }
            let has_axial = entry.live_axial_effectors.iter().any(|e| {
                e.is_some_and(|eff| {
                    (eff.position_weight.is_finite() && eff.position_weight > 1e-4)
                        || (eff.orientation_weight.is_finite() && eff.orientation_weight > 1e-4)
                })
            });
            if has_axial {
                return Some(entry.live_axial_effectors);
            }
        }
        None
    }
}

/// Wait-free SPMC 4-slot snapshot queue delivering [`CrSkeletonFrame`] batches from the RAGE
/// script fiber to any number of concurrent `sysTaskManager` `crSkeleton::Update` worker threads
/// with zero frame drops and a ~2 ns non-target pointer filter.
#[derive(Debug, Default)]
pub struct CrSkeletonWriteQueue {
    inner: SpmcSnapshotRing<CrSkeletonFrameSlot, CR_SKELETON_SPMC_SLOTS>,
    pre_ik_poses: PreIkActorPoseTable,
    write_epoch: AtomicU64,
    active_actor_count: AtomicUsize,
    single_actor_skel_ptr: AtomicUsize,
    actor_ptr_bloom: AtomicU64,
}

impl CrSkeletonWriteQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Access the lock-free 16-slot pre-IK seqlock pose table.
    #[inline]
    pub fn pre_ik_poses(&self) -> &PreIkActorPoseTable {
        &self.pre_ik_poses
    }

    /// Read the latest pre-IK canonical world bone transforms for `cr_skeleton_ptr` (returns `Some(tick)`).
    #[inline]
    pub fn read_pre_ik_pose(
        &self,
        cr_skeleton_ptr: usize,
        out: &mut Vec<(u16, TransformPod)>,
    ) -> Option<u64> {
        self.pre_ik_poses.read_by_skeleton_ptr(cr_skeleton_ptr, out)
    }

    /// Zero-allocation atomic update of solved arm swivel angles (rad) for `cr_skeleton_ptr`.
    #[inline]
    pub fn record_six_dof_swivels(&self, cr_skeleton_ptr: usize, swivels: &[f32; 4]) {
        self.pre_ik_poses.record_swivels(cr_skeleton_ptr, swivels);
    }

    /// Read the latest persisted elbow swivel angle (rad) for `(cr_skeleton_ptr, limb_slot)`.
    #[inline]
    pub fn read_six_dof_swivel(&self, cr_skeleton_ptr: usize, limb_slot: usize) -> Option<f32> {
        self.pre_ik_poses.read_swivel(cr_skeleton_ptr, limb_slot)
    }

    pub fn has_published(&self) -> bool {
        self.inner.has_published()
    }

    /// Total active reader pins across all SPMC slots (diagnostic/test helper).
    pub fn active_readers_total(&self) -> u32 {
        self.inner.active_readers_total()
    }

    /// ~2 ns single-atomic fast path consulted at the top of `crSkeleton::Update`.
    #[inline]
    pub fn has_active_overrides(&self) -> bool {
        self.active_actor_count.load(Ordering::Acquire) > 0
    }

    /// ~2 ns fast non-target pointer filter rejecting NPCs/horses before touching the SPMC ring.
    ///
    /// Uses an exact single-pointer check when `active_actor_count == 1`, and a 64-bit pointer
    /// hash bloom filter when multiple actors have active overrides.
    #[inline]
    pub fn might_match_skeleton_ptr(&self, cr_skeleton_ptr: usize) -> bool {
        if cr_skeleton_ptr == 0 {
            return false;
        }
        let count = self.active_actor_count.load(Ordering::Acquire);
        if count == 0 {
            return false;
        }
        if count == 1 {
            let single = self.single_actor_skel_ptr.load(Ordering::Acquire);
            if single != 0 {
                return single == cr_skeleton_ptr;
            }
        }
        let bloom = self.actor_ptr_bloom.load(Ordering::Acquire);
        let mask = skeleton_ptr_bloom_mask(cr_skeleton_ptr);
        (bloom & mask) == mask
    }

    /// Acquire a wait-free SPMC snapshot guard **strictly outside** any `seh::try_seh` block.
    #[inline]
    pub fn acquire_snapshot(&self) -> CrSkeletonSnapshotGuard<'_> {
        CrSkeletonSnapshotGuard {
            guard: self.inner.acquire_slot(),
            pre_ik_poses: &self.pre_ik_poses,
            write_epoch: &self.write_epoch,
        }
    }

    /// Zero-allocation helper acquiring a wait-free SPMC snapshot and copying out any active
    /// Stage-2 live 2-bone IK pins and pelvis offset for `cr_skeleton_ptr`.
    ///
    /// Always call **outside** `seh::try_seh` (the returned tuple is `Copy` and contains zero
    /// `Drop` types, so it can safely be passed into a subsequent `seh::try_seh` block).
    #[inline]
    pub fn acquire_live_ik_snapshot(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        is_fresh_pose: bool,
    ) -> Option<LiveIkPelvisSnapshot> {
        if !self.might_match_skeleton_ptr(cr_skeleton_ptr) {
            return None;
        }
        let snapshot = self.acquire_snapshot();
        snapshot.live_ik_and_pelvis_for_skeleton(cr_skeleton_ptr, total_bones, is_fresh_pose)
    }

    /// Zero-allocation helper acquiring a wait-free SPMC snapshot and copying out any active
    /// Stage-2 non-limb axial 6-DoF effectors (`Head`/`Pelvis`/`Spine`) for `cr_skeleton_ptr`.
    #[inline]
    pub fn acquire_live_axial_effectors(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
    ) -> Option<[Option<LiveAxialEffector>; 3]> {
        if !self.might_match_skeleton_ptr(cr_skeleton_ptr) {
            return None;
        }
        let snapshot = self.acquire_snapshot();
        snapshot.live_axial_effectors_for_skeleton(cr_skeleton_ptr, total_bones)
    }

    /// Revoke even pinned snapshots. Never wait for the animation workers to unpin.
    pub(crate) fn revoke_writes(&self) {
        self.write_epoch.fetch_add(1, Ordering::AcqRel);
        self.active_actor_count.store(0, Ordering::Release);
        self.single_actor_skel_ptr.store(0, Ordering::Release);
        self.actor_ptr_bloom.store(0, Ordering::Release);
    }

    /// Clear all active overrides (e.g., when no animation or pose layer is active).
    pub fn clear(&self, tick: u64) {
        self.revoke_writes();
        self.pre_ik_poses.clear_all();
        let _ = self.inner.publish_with(|slot| {
            slot.write_epoch = self.write_epoch.load(Ordering::Acquire);
            slot.frame.tick = tick;
            slot.frame.actors.clear();
            slot.actor_exec_states.clear();
        });
    }

    /// Clear and populate a free SPMC ring slot for `tick`, then publish it atomically along with
    /// the fast pointer filter (`single_actor_skel_ptr` + `actor_ptr_bloom`).
    pub fn publish_tick(
        &self,
        tick: u64,
        fill: impl FnOnce(&mut Vec<CrActorSkeletonOverride>),
    ) -> bool {
        self.publish_tick_with_fits(tick, fill, |_| None)
    }

    pub(crate) fn publish_tick_with_fits(
        &self,
        tick: u64,
        fill: impl FnOnce(&mut Vec<CrActorSkeletonOverride>),
        fit_for: impl Fn(EntityHandle) -> Option<std::sync::Arc<FitReceipt>>,
    ) -> bool {
        let mut published_count = 0usize;
        let mut new_single = 0usize;
        let mut new_bloom = 0u64;
        let mut expected_pre_ik_ptrs = [0usize; MAX_PRE_IK_SLOTS];

        let ok = self.inner.publish_with(|slot| {
            slot.write_epoch = self.write_epoch.load(Ordering::Acquire);
            slot.frame.tick = tick;
            slot.frame.actors.clear();
            fill(&mut slot.frame.actors);
            published_count = slot.frame.actors.len();

            if slot.actor_exec_states.len() < published_count {
                slot.actor_exec_states
                    .resize_with(published_count, ActorSlotExecState::default);
            } else {
                slot.actor_exec_states.truncate(published_count);
            }
            for (st, actor) in slot.actor_exec_states.iter_mut().zip(&slot.frame.actors) {
                st.reset_mut();
                st.fit = fit_for(actor.actor);
            }

            if published_count == 1 {
                new_single = slot.frame.actors[0].cr_skeleton_ptr;
            }
            for entry in &slot.frame.actors {
                new_bloom |= skeleton_ptr_bloom_mask(entry.cr_skeleton_ptr);
                let sidx = entry.pre_ik_slot_idx as usize;
                if sidx < MAX_PRE_IK_SLOTS {
                    expected_pre_ik_ptrs[sidx] = entry.cr_skeleton_ptr;
                }
            }
        });

        if ok {
            self.pre_ik_poses.reconcile_slots(&expected_pre_ik_ptrs);
            // Publish order: snapshot (done above) -> bloom -> single -> active_actor_count.
            // Ensures a consumer passing `might_match_skeleton_ptr` always observes the new slot.
            self.actor_ptr_bloom.store(new_bloom, Ordering::Release);
            self.single_actor_skel_ptr
                .store(new_single, Ordering::Release);
            self.active_actor_count
                .store(published_count, Ordering::Release);
        }
        ok
    }

    /// Consume and inspect the latest published skeleton frame without blocking or dropping.
    pub fn consume_latest<R>(&self, f: impl FnOnce(&CrSkeletonFrame, bool) -> R) -> Option<R> {
        self.inner.consume_latest(|slot, fresh| f(&slot.frame, fresh))
    }

    /// Convenience wrapper for Stage 1 pre-expression `crFrame` injection (not for use inside
    /// `seh::try_seh`; SEH callers should pin [`Self::acquire_snapshot`] outside `try_seh`).
    #[allow(clippy::too_many_arguments)]
    pub fn try_apply_pre_expression_cr_frame(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        layout: &CrFrameLayoutSpec,
        frame_buffer: &mut [u8],
        pose_entries: Option<&[u8]>,
        dofs_bytes: Option<&[u8]>,
        num_dofs: usize,
    ) -> (bool, CrFrameInjectionResult) {
        if !self.might_match_skeleton_ptr(cr_skeleton_ptr) {
            return (false, CrFrameInjectionResult::default());
        }
        let snapshot = self.acquire_snapshot();
        snapshot.apply_pre_expression_cr_frame(
            cr_skeleton_ptr,
            total_bones,
            layout,
            frame_buffer,
            pose_entries,
            dofs_bytes,
            num_dofs,
        )
    }

    /// Convenience wrapper for Stage 2 post-pose `crSkeleton` application (fallback
    /// `PostAnimPreSkinning` + always-on `PostFacialAndHelper`).
    pub fn try_apply_stage2_for_transform_v_skeleton(
        &self,
        cr_skeleton_ptr: usize,
        total_bones: u32,
        is_fresh_pose: bool,
        local_transforms: &mut [RageTransformV],
    ) -> Stage2SkeletonApplyResult {
        if !self.might_match_skeleton_ptr(cr_skeleton_ptr) {
            return Stage2SkeletonApplyResult::default();
        }
        let snapshot = self.acquire_snapshot();
        snapshot.apply_stage2_for_transform_v_skeleton(
            cr_skeleton_ptr,
            total_bones,
            is_fresh_pose,
            local_transforms,
        )
    }

    /// Apply pre-resolved [`ResolvedPoseLayer`]s for a live `crSkeleton*` pointer (`TransformV48`
    /// format) without blocking or dropping.
    ///
    /// Note: Callers running under `seh::try_seh` should acquire [`Self::acquire_snapshot`]
    /// **outside** `seh::try_seh` and call [`CrSkeletonSnapshotGuard::apply_for_transform_v_skeleton`]
    /// inside `seh::try_seh` so no `Drop` guard exists inside the SEH block.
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
        if !self.might_match_skeleton_ptr(cr_skeleton_ptr) {
            return (false, 0, None);
        }
        let snapshot = self.acquire_snapshot();
        snapshot.apply_for_transform_v_skeleton(
            cr_skeleton_ptr,
            total_bones,
            pass,
            is_fresh_pose,
            local_transforms,
        )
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
        let snapshot = self.acquire_snapshot();
        let mut written = 0usize;
        for entry in &snapshot.frame().actors {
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
            canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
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
                owns_full_body_root: false,
                batch: CrSkeletonWriteBatch::new(),
                resolved_layers: vec![layer],
                self_collision: SelfCollisionArmIndices::default(),
                ..Default::default()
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
            torso_half_width_m: 0.21,
            torso_depth_front_m: 0.21,
            torso_depth_back_m: 0.21,
            torso_pelvis_ext_m: 0.12,
            arm_radius_m: 0.055,
            soft_margin_m: 0.0275,
            blend_weight: 1.0,
            ..Default::default()
        };

        let pushed = resolve_arm_torso_self_collision(&mut locals, &objects, &spec);
        assert_eq!(pushed, 1, "only penetrating left arm should be pushed out");
        assert_eq!(
            locals[0].translation, [0.0, 0.0, 0.0, 0.0],
            "arm self-collision must never shift root Z (Phase D terrain grounding owns root Z)"
        );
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
                name: "SKEL_ROOT".into(),
                default_rot: [q0.x, q0.y, q0.z, q0.w],
                default_pos: [0.0, 0.0, 0.1],
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_rest_local_rot: [q0.x, q0.y, q0.z, q0.w],
                retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
            },
            LiveRestBone {
                bone_index: 1,
                engine_bone_id: 100,
                parent_index: -1, // root of sub-skeleton 1, attached to bone 0!
                name: "SKEL_Pelvis".into(),
                default_rot: [q1.x, q1.y, q1.z, q1.w],
                default_pos: [1.0, 0.0, 0.0],
                rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_rest_local_rot: [q1.x, q1.y, q1.z, q1.w],
                retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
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

        let positions =
            compute_live_rest_object_positions(&bones, &[(0, 1, None), (1, 1, Some(0))]);
        assert!((positions[0][2] - 0.1).abs() < 1e-5);
        // Bone 0 rotated +90 deg around Z maps local +X (1,0,0) -> (0, 1, 0) + (0, 0, 0.1).
        assert!(positions[1][0].abs() < 1e-4);
        assert!((positions[1][1] - 1.0).abs() < 1e-4);
        assert!((positions[1][2] - 0.1).abs() < 1e-4);
    }

    #[test]
    fn self_collision_blend_weight_zero_performs_zero_pushout() {
        let locals = [RageTransformV::IDENTITY; 6];
        let mut objects = [RageTransformV::IDENTITY; 6];
        objects[0].translation = [0.0, 0.0, 0.0, 0.0];
        objects[1].translation = [0.0, 0.0, 0.45, 0.0];
        objects[2].translation = [-0.18, 0.0, 0.42, 0.0];
        objects[3].translation = [-0.08, 0.05, 0.20, 0.0];
        objects[4].translation = [-0.04, 0.05, 0.02, 0.0];
        objects[5].translation = [0.0, 0.0, -1.20, 0.0];

        for invalid_w in [0.0f32, -0.5, f32::NAN, f32::NEG_INFINITY] {
            let mut locals_copy = locals;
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
                r_upper_arm_idx: 2,
                r_forearm_idx: 3,
                r_hand_idx: 4,
                torso_half_width_m: 0.21,
                torso_depth_front_m: 0.21,
                torso_depth_back_m: 0.21,
                torso_pelvis_ext_m: 0.12,
                arm_radius_m: 0.055,
                soft_margin_m: 0.0275,
                blend_weight: invalid_w,
                ..Default::default()
            };
            let pushed = resolve_arm_torso_self_collision(&mut locals_copy, &objects, &spec);
            assert_eq!(pushed, 0, "blend_weight={invalid_w} must do 0 pushout");
            assert_eq!(locals_copy, locals, "locals must remain untouched");
        }
    }

    #[test]
    fn self_collision_anisotropic_ellipse_respects_slim_front_wide_ribcage_and_live_frame() {
        // Slim torso in RAGE object space (-X=L, +X=R, +Y=Forward, +Z=Up):
        // half_width=0.17, depth_front=0.10, depth_back=0.09, arm_r=0.04, soft_margin=0.02
        // => rx = 0.21 m, ry_front = 0.14 m (clear >= 0.16 m), ry_back = 0.13 m.
        let make_base_objects = || {
            let mut objects = [RageTransformV::IDENTITY; 8];
            objects[0].translation = [0.0, 0.0, 0.95, 0.0]; // Pelvis
            objects[1].translation = [0.0, 0.0, 1.40, 0.0]; // Chest
            objects[2].translation = [-0.18, 0.0, 1.38, 0.0]; // L_UpperArm
            objects[5].translation = [0.18, 0.0, 1.38, 0.0]; // R_UpperArm
            objects[6].translation = [0.38, 0.0, 1.18, 0.0]; // clear R_Forearm
            objects[7].translation = [0.42, 0.0, 0.95, 0.0]; // clear R_Hand
            objects
        };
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
            r_forearm_idx: 6,
            r_hand_idx: 7,
            torso_half_width_m: 0.17,
            torso_depth_front_m: 0.10,
            torso_depth_back_m: 0.09,
            torso_pelvis_ext_m: 0.11,
            arm_radius_m: 0.04,
            soft_margin_m: 0.02,
            blend_weight: 1.0,
            ..Default::default()
        };

        // 1) Hand & forearm crossing 0.17 m strictly in front of the slim chest (`+Y`):
        //    `ry_front = 0.14 m`, `signed_clearance = 0.17 - 0.14 = 0.03 m >= soft_margin (0.02 m)`
        //    -> MUST NOT be falsely pushed out!
        let mut locals_front = [RageTransformV::IDENTITY; 8];
        let mut objs_front = make_base_objects();
        objs_front[3].translation = [-0.02, 0.17, 1.18, 0.0];
        objs_front[4].translation = [0.0, 0.17, 1.10, 0.0];
        let pushed_front = resolve_arm_torso_self_collision(&mut locals_front, &objs_front, &spec);
        assert_eq!(
            pushed_front, 0,
            "hand 0.17m in front of slim chest (ry=0.14, margin=0.02) must NOT be falsely pushed"
        );
        assert_eq!(locals_front[2].rotation, RageTransformV::IDENTITY.rotation);

        // 2) Hand & forearm 0.15 m laterally into the wider ribcage (`-X`, `y = 0`):
        //    `rx = 0.21 m`, `signed_clearance = 0.15 - 0.21 = -0.06 m < 0`
        //    -> MUST be pushed cleanly outward past `rx = 0.21 m`!
        let mut locals_side = [RageTransformV::IDENTITY; 8];
        let mut objs_side = make_base_objects();
        objs_side[3].translation = [-0.15, 0.0, 1.18, 0.0];
        objs_side[4].translation = [-0.15, 0.0, 1.00, 0.0];
        let pushed_side = resolve_arm_torso_self_collision(&mut locals_side, &objs_side, &spec);
        assert_eq!(
            pushed_side, 1,
            "hand 0.15m laterally inside wide ribcage (rx=0.21) MUST be pushed outward"
        );
        let q_push = locals_side[2].rotation_quat();
        let sh = objs_side[2].translation_vec3();
        let new_el = sh + q_push.mul_vec3(objs_side[3].translation_vec3() - sh);
        let new_hn = sh + q_push.mul_vec3(objs_side[4].translation_vec3() - sh);
        assert!(
            new_el.x <= -0.205 && new_hn.x <= -0.205,
            "pushed lateral arm must clear rx=0.21m ribcage outward, got el={new_el:?} hn={new_hn:?}"
        );

        // 3) Asymmetric front vs back depth in Canonical space (`+X=L, -X=R, -Y=Forward, +Z=Up`):
        //    `depth_front = 0.16, depth_back = 0.08, arm_r = 0.04, margin = 0.02`
        //    => `ry_front = 0.20` (on `-Y`), `ry_back = 0.12` (on `+Y`).
        let asym_spec = SelfCollisionArmIndices {
            torso_depth_front_m: 0.16,
            torso_depth_back_m: 0.08,
            ..spec
        };
        let mut canon_objs = [RageTransformV::IDENTITY; 8];
        canon_objs[0].translation = [0.0, 0.0, 0.95, 0.0];
        canon_objs[1].translation = [0.0, 0.0, 1.40, 0.0];
        canon_objs[2].translation = [0.18, 0.0, 1.38, 0.0]; // L_UpperArm = +X in Canonical
        canon_objs[5].translation = [-0.18, 0.0, 1.38, 0.0]; // R_UpperArm = -X in Canonical
        canon_objs[6].translation = [-0.40, 0.0, 1.18, 0.0];
        canon_objs[7].translation = [-0.42, 0.0, 0.95, 0.0];

        // 0.15 m behind spine (`+Y` in Canonical -> `dy = -0.15 < 0`, `ry_back = 0.12`): clear!
        canon_objs[3].translation = [0.0, 0.15, 1.18, 0.0];
        canon_objs[4].translation = [0.0, 0.15, 1.08, 0.0];
        let mut canon_locals_back = [RageTransformV::IDENTITY; 8];
        assert_eq!(
            resolve_arm_torso_self_collision(&mut canon_locals_back, &canon_objs, &asym_spec),
            0,
            "0.15m behind shallow back (ry_back=0.12, margin=0.02) in Canonical space must be clear"
        );

        // 0.15 m in front of deep chest (`-Y` in Canonical -> `dy = +0.15 > 0`, `ry_front = 0.20`): pushed!
        canon_objs[3].translation = [0.0, -0.15, 1.18, 0.0];
        canon_objs[4].translation = [0.0, -0.15, 1.08, 0.0];
        let mut canon_locals_front = [RageTransformV::IDENTITY; 8];
        assert_eq!(
            resolve_arm_torso_self_collision(&mut canon_locals_front, &canon_objs, &asym_spec),
            1,
            "0.15m inside deep anterior chest (ry_front=0.20) in Canonical space must push outward"
        );

        // 4) Hand raised overhead well above chest (`z = 1.70..1.90` vs `chest z = 1.40`) must NOT false-trigger!
        let mut locals_overhead = [RageTransformV::IDENTITY; 8];
        let mut objs_overhead = make_base_objects();
        objs_overhead[3].translation = [-0.08, 0.0, 1.65, 0.0];
        objs_overhead[4].translation = [-0.02, 0.0, 1.90, 0.0];
        assert_eq!(
            resolve_arm_torso_self_collision(&mut locals_overhead, &objs_overhead, &spec),
            0,
            "arm raised overhead above chest cap must NOT false-trigger torso self-collision"
        );
    }

    #[test]
    fn per_actor_additive_tracking_and_fast_pointer_filter_work_for_multiple_actors() {
        let queue = CrSkeletonWriteQueue::new();
        let ptr_a = 0x0000_01A0_0000_1000usize;
        let ptr_b = 0x0000_01A0_0000_2040usize;
        let ptr_npc = 0x0000_01A0_0000_9990usize;
        let delta_a = Quat::from_rotation_z(0.4);
        let delta_b = Quat::from_rotation_z(-0.3);

        let mk_layer = |id: u64, q: Quat| ResolvedPoseLayer {
            layer_id: id,
            priority: 20,
            mode: PoseLayerMode::Additive,
            retarget: PoseRetargetMode::CanonicalDelta,
            pass: CrSkeletonPassOrder::PostAnimPreSkinning,
            weight: 1.0,
            canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
            writes: vec![ResolvedBoneWrite {
                bone_index: 1,
                engine_bone_id: 21030,
                local_rotation: Some([q.x, q.y, q.z, q.w]),
                local_translation: None,
                local_scale: None,
                rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                rest_local_pos: [0.0; 3],
                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                weight: 1.0,
                apply_translation: false,
            }],
        };

        // Single-actor fast exact filter check.
        assert!(queue.publish_tick(10, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(1, 1),
                cr_skeleton_ptr: ptr_a,
                expected_bone_count: 4,
                skel_scale: 1.0,
                resolved_layers: vec![mk_layer(1, delta_a)],
                ..Default::default()
            });
        }));
        assert!(queue.might_match_skeleton_ptr(ptr_a));
        assert!(!queue.might_match_skeleton_ptr(ptr_b));
        assert!(!queue.might_match_skeleton_ptr(ptr_npc));

        // Multi-actor bloom filter + independent per-actor additive tick tracking.
        assert!(queue.publish_tick(11, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(1, 1),
                cr_skeleton_ptr: ptr_a,
                expected_bone_count: 4,
                skel_scale: 1.0,
                resolved_layers: vec![mk_layer(1, delta_a)],
                ..Default::default()
            });
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(2, 1),
                cr_skeleton_ptr: ptr_b,
                expected_bone_count: 4,
                skel_scale: 1.0,
                resolved_layers: vec![mk_layer(2, delta_b)],
                ..Default::default()
            });
        }));
        assert!(queue.might_match_skeleton_ptr(ptr_a));
        assert!(queue.might_match_skeleton_ptr(ptr_b));

        // Non-fresh apply on Actor A must NOT skip non-fresh apply on Actor B on the same tick!
        let mut locals_a = [RageTransformV::IDENTITY; 4];
        let mut locals_b = [RageTransformV::IDENTITY; 4];
        let (ma1, wa1, _) = queue.try_apply_for_transform_v_skeleton(
            ptr_a,
            4,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            false,
            &mut locals_a,
        );
        let (mb1, wb1, _) = queue.try_apply_for_transform_v_skeleton(
            ptr_b,
            4,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            false,
            &mut locals_b,
        );
        assert!(ma1 && wa1 == 1, "Actor A must apply additive on tick 11");
        assert!(
            mb1 && wb1 == 1,
            "Actor B must ALSO apply additive on tick 11 without cross-actor skip"
        );
        assert!(locals_a[1].rotation_quat().angle_between(delta_a) < 1e-4);
        assert!(locals_b[1].rotation_quat().angle_between(delta_b) < 1e-4);

        // Second non-fresh call on same tick 11 skips BOTH A and B independently.
        let (ma2, wa2, _) = queue.try_apply_for_transform_v_skeleton(
            ptr_a,
            4,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            false,
            &mut locals_a,
        );
        let (mb2, wb2, _) = queue.try_apply_for_transform_v_skeleton(
            ptr_b,
            4,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            false,
            &mut locals_b,
        );
        assert!(ma2 && wa2 == 0);
        assert!(mb2 && wb2 == 0);
        assert_eq!(queue.active_readers_total(), 0);
    }

    #[test]
    fn cr_skeleton_write_queue_8_worker_spmc_stress_has_zero_dropped_frames() {
        let queue = Arc::new(CrSkeletonWriteQueue::new());
        let done = Arc::new(AtomicBool::new(false));
        let barrier = Arc::new(std::sync::Barrier::new(9));
        let drops = Arc::new(AtomicU64::new(0));
        let total_applies = Arc::new(AtomicU64::new(0));
        let skel_ptr = 0x0000_0200_1234_0000usize;

        assert!(queue.publish_tick(1, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(7, 1),
                cr_skeleton_ptr: skel_ptr,
                expected_bone_count: 4,
                skel_scale: 1.0,
                resolved_layers: vec![ResolvedPoseLayer {
                    layer_id: 1,
                    priority: 10,
                    mode: PoseLayerMode::Override,
                    retarget: PoseRetargetMode::EngineLocalRaw,
                    pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                    weight: 1.0,
                    canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
                    writes: vec![ResolvedBoneWrite {
                        bone_index: 1,
                        engine_bone_id: 100,
                        local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                        local_translation: Some([0.01, 0.01, 0.01]),
                        local_scale: None,
                        rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                        rest_local_pos: [0.0; 3],
                        parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                        weight: 1.0,
                        apply_translation: true,
                    }],
                }],
                ..Default::default()
            });
        }));

        let mut workers = Vec::new();
        for _ in 0..8 {
            let q = Arc::clone(&queue);
            let d = Arc::clone(&done);
            let b = Arc::clone(&barrier);
            let dr = Arc::clone(&drops);
            let ta = Arc::clone(&total_applies);
            workers.push(std::thread::spawn(move || {
                b.wait();
                let mut locals = [RageTransformV::IDENTITY; 4];
                let mut last_tick = 0u64;
                let mut local_applies = 0u64;
                while !d.load(Ordering::Acquire) || local_applies < 200 {
                    match q.consume_latest(|frame, _| frame.tick) {
                        Some(t) => {
                            assert!(t >= last_tick, "tick went backwards: {t} < {last_tick}");
                            last_tick = t;
                        }
                        None => {
                            dr.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    let (matched, written, _) = q.try_apply_for_transform_v_skeleton(
                        skel_ptr,
                        4,
                        CrSkeletonPassOrder::PostAnimPreSkinning,
                        true,
                        &mut locals,
                    );
                    if !matched || written != 1 {
                        dr.fetch_add(1, Ordering::Relaxed);
                    } else {
                        // All 3 translation axes were written atomically from the same tick.
                        assert_eq!(locals[1].translation[0], locals[1].translation[1]);
                        assert_eq!(locals[1].translation[1], locals[1].translation[2]);
                        local_applies += 1;
                    }
                }
                ta.fetch_add(local_applies, Ordering::Relaxed);
            }));
        }

        barrier.wait();
        for tick in 2..=4_000u64 {
            let v = ((tick % 500) as f32) * 0.001;
            let ok = queue.publish_tick(tick, |actors| {
                actors.push(CrActorSkeletonOverride {
                    actor: EntityHandle::new(7, 1),
                    cr_skeleton_ptr: skel_ptr,
                    expected_bone_count: 4,
                    skel_scale: 1.0,
                    resolved_layers: vec![ResolvedPoseLayer {
                        layer_id: 1,
                        priority: 10,
                        mode: PoseLayerMode::Override,
                        retarget: PoseRetargetMode::EngineLocalRaw,
                        pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                        weight: 1.0,
                        canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
                        writes: vec![ResolvedBoneWrite {
                            bone_index: 1,
                            engine_bone_id: 100,
                            local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                            local_translation: Some([v, v, v]),
                            local_scale: None,
                            rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                            rest_local_pos: [0.0; 3],
                            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                            weight: 1.0,
                            apply_translation: true,
                        }],
                    }],
                    ..Default::default()
                });
            });
            assert!(ok, "publish_tick failed at tick {tick}");
        }
        done.store(true, Ordering::Release);

        for w in workers {
            w.join().expect("worker thread completes");
        }

        assert_eq!(drops.load(Ordering::Acquire), 0, "SPMC ring must drop 0 frames");
        assert!(total_applies.load(Ordering::Acquire) >= 1_600);
        assert_eq!(queue.active_readers_total(), 0);
    }

    fn write_u16_le(buf: &mut [u8], off: usize, val: u16) {
        buf[off..off + 2].copy_from_slice(&val.to_le_bytes());
    }

    fn read_vec4_le(buf: &[u8], off: usize) -> [f32; 4] {
        [
            f32::from_le_bytes(buf[off..off + 4].try_into().unwrap()),
            f32::from_le_bytes(buf[off + 4..off + 8].try_into().unwrap()),
            f32::from_le_bytes(buf[off + 8..off + 12].try_into().unwrap()),
            f32::from_le_bytes(buf[off + 12..off + 16].try_into().unwrap()),
        ]
    }

    fn write_vec4_le(buf: &mut [u8], off: usize, v: [f32; 4]) {
        for (i, f) in v.iter().enumerate() {
            buf[off + i * 4..off + (i + 1) * 4].copy_from_slice(&f.to_le_bytes());
        }
    }

    #[test]
    fn cr_frame_layout_spec_rdr2_verified_and_gta6_fail_closed() {
        let rdr2 = CrFrameLayoutSpec::rdr2_rage8();
        assert!(rdr2.is_verified());
        assert_eq!(rdr2.exprs_task_buffer_offset, 0x28);
        assert_eq!(rdr2.exprs_task_creature_offset, 0x30);
        assert_eq!(rdr2.exprs_task_framedata_offset, 0x38);
        assert_eq!(rdr2.exprs_task_pose_entries_offset, 0x40);
        assert_eq!(rdr2.expr_task_buffer_offset, 0x28);
        assert_eq!(rdr2.expr_task_creature_offset, 0x38);
        assert_eq!(rdr2.expr_task_framedata_offset, 0x40);
        assert_eq!(rdr2.expr_task_pose_entries_offset, 0x58);
        assert_eq!(rdr2.creature_skeleton_offset, 0x50);
        assert_eq!(rdr2.framedata_dofs_offset, 0x00);
        assert_eq!(rdr2.framedata_num_dofs_offset, 0x2C);
        assert_eq!(rdr2.framedata_frame_size_offset, 0x3A);
        assert_eq!(rdr2.dof_stride, 0x06);
        assert_eq!(rdr2.pose_entry_stride, 0x10);

        let gta6 = CrFrameLayoutSpec::gta6_rage9_unverified();
        assert!(!gta6.is_verified(), "GTA VI CrFrameLayoutSpec must fail closed");

        // Unverified layout must write 0 bytes into frame buffer.
        let mut buf = [0xAAu8; 0x80];
        let mut rot_m = [0u64; STAGE1_BONE_MASK_WORDS];
        let mut trans_m = [0u64; STAGE1_BONE_MASK_WORDS];
        let res = apply_resolved_pose_layers_to_cr_frame_buffer(
            &[],
            1.0,
            false,
            true,
            &gta6,
            &mut buf,
            None,
            None,
            0,
            &mut rot_m,
            &mut trans_m,
        );
        assert_eq!(res.dofs_written, 0);
        assert_eq!(buf, [0xAAu8; 0x80]);
    }

    #[test]
    fn cr_frame_injection_guards_sentinel_read_off_and_zeroes_mover_tracks() {
        let layout = CrFrameLayoutSpec::rdr2_rage8();
        // m_FrameSize = 0x90 -> safe_write_limit = 0x70;
        // [0x70..0x80) = 0xFF read-only sentinel, [0x80..0x90) = shared scratch/discard slot.
        let frame_size = 0x90usize;
        let sentinel_off = frame_size - 0x20;
        let scratch_off = frame_size - 0x10;
        let mut buf = vec![0u8; frame_size];
        // Fill sentinel with 0xFF and scratch with 0xCC so any write is immediately caught.
        buf[sentinel_off..scratch_off].fill(0xFF);
        buf[scratch_off..frame_size].fill(0xCC);
        // Bone 0 read_off = 0x00 (distinct from write_off = 0x10) to prove read_off is NEVER written!
        write_vec4_le(&mut buf, 0x00, [0.0, 0.0, 0.0, 1.0]);
        write_vec4_le(&mut buf, 0x10, [0.0, 0.0, 0.0, 1.0]);
        // Bone 0 trans write_off = 0x20
        write_vec4_le(&mut buf, 0x20, [0.0, 0.0, 0.0, 0.0]);
        // Mover tracks in buffer: track 5 @ 0x40, track 6 @ 0x50
        write_vec4_le(&mut buf, 0x40, [1.5, -2.0, 0.25, 0.0]);
        write_vec4_le(
            &mut buf,
            0x50,
            [
                0.0,
                0.0,
                core::f32::consts::FRAC_1_SQRT_2,
                core::f32::consts::FRAC_1_SQRT_2,
            ],
        );

        // Pose entries for 3 bones (stride 0x10):
        // Bone 0: rot_read=0x00, rot_write=0x10, trans_read=0x20, trans_write=0x20 (safe!)
        // Bone 1: rot_read=sentinel_off, rot_write=sentinel_off (MUST BE REJECTED!)
        // Bone 2: rot_read=scratch_off, rot_write=scratch_off (MUST BE REJECTED!)
        let mut pose_entries = vec![0u8; 3 * layout.pose_entry_stride];
        // Bone 0
        write_u16_le(&mut pose_entries, 0x00, 0x20); // trans_read
        write_u16_le(&mut pose_entries, 0x02, 0x00); // rot_read
        write_u16_le(&mut pose_entries, 0x04, sentinel_off as u16); // scale_read
        write_u16_le(&mut pose_entries, 0x06, 0x20); // trans_write
        write_u16_le(&mut pose_entries, 0x08, 0x10); // rot_write
        write_u16_le(&mut pose_entries, 0x0A, scratch_off as u16); // scale_write
        // Bone 1 (points at sentinel)
        write_u16_le(&mut pose_entries, 0x10, sentinel_off as u16);
        write_u16_le(&mut pose_entries, 0x12, sentinel_off as u16);
        write_u16_le(&mut pose_entries, 0x14, sentinel_off as u16);
        write_u16_le(&mut pose_entries, 0x16, sentinel_off as u16);
        write_u16_le(&mut pose_entries, 0x18, sentinel_off as u16);
        write_u16_le(&mut pose_entries, 0x1A, sentinel_off as u16);
        // Bone 2 (points at scratch)
        write_u16_le(&mut pose_entries, 0x20, scratch_off as u16);
        write_u16_le(&mut pose_entries, 0x22, scratch_off as u16);
        write_u16_le(&mut pose_entries, 0x24, scratch_off as u16);
        write_u16_le(&mut pose_entries, 0x26, scratch_off as u16);
        write_u16_le(&mut pose_entries, 0x28, scratch_off as u16);
        write_u16_le(&mut pose_entries, 0x2A, scratch_off as u16);

        // crFrameData::m_Dofs (3 DOFs: track 5 @ 0x40, track 6 @ 0x50, and a sentinel track 5 @ sentinel_off)
        let mut dofs = vec![0u8; 3 * layout.dof_stride];
        write_u16_le(&mut dofs, 0, 0x40);
        dofs[4] = CR_FRAME_TRACK_MOVER_TRANSLATION;
        write_u16_le(&mut dofs, 6, 0x50);
        dofs[10] = CR_FRAME_TRACK_MOVER_ROTATION;
        write_u16_le(&mut dofs, 12, sentinel_off as u16);
        dofs[16] = CR_FRAME_TRACK_MOVER_TRANSLATION;

        let target_q = Quat::from_rotation_z(FRAC_PI_4);
        let layers = vec![ResolvedPoseLayer {
            layer_id: 1,
            priority: 10,
            mode: PoseLayerMode::Override,
            retarget: PoseRetargetMode::EngineLocalRaw,
            pass: CrSkeletonPassOrder::PostAnimPreSkinning,
            weight: 1.0,
            canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
            writes: vec![
                ResolvedBoneWrite {
                    bone_index: 0,
                    engine_bone_id: 56200,
                    local_rotation: Some([target_q.x, target_q.y, target_q.z, target_q.w]),
                    local_translation: Some([0.1, 0.2, 0.3]),
                    local_scale: None,
                    rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                    rest_local_pos: [0.0; 3],
                    parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    weight: 1.0,
                    apply_translation: true,
                },
                ResolvedBoneWrite {
                    bone_index: 1,
                    engine_bone_id: 21030,
                    local_rotation: Some([target_q.x, target_q.y, target_q.z, target_q.w]),
                    local_translation: None,
                    local_scale: None,
                    rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                    rest_local_pos: [0.0; 3],
                    parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    weight: 1.0,
                    apply_translation: false,
                },
                ResolvedBoneWrite {
                    bone_index: 2,
                    engine_bone_id: 14410,
                    local_rotation: Some([target_q.x, target_q.y, target_q.z, target_q.w]),
                    local_translation: None,
                    local_scale: None,
                    rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                    rest_local_pos: [0.0; 3],
                    parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    weight: 1.0,
                    apply_translation: false,
                },
            ],
        }];

        let mut rot_mask = [0u64; STAGE1_BONE_MASK_WORDS];
        let mut trans_mask = [0u64; STAGE1_BONE_MASK_WORDS];
        let res = apply_resolved_pose_layers_to_cr_frame_buffer(
            &layers,
            1.0,
            false,
            true,
            &layout,
            &mut buf,
            Some(&pose_entries),
            Some(&dofs),
            3,
            &mut rot_mask,
            &mut trans_mask,
        );

        assert_eq!(res.dofs_written, 2, "only bone 0 rot+trans should be written");
        assert_eq!(res.bone_writes_complete, 1);
        assert_eq!(res.bone_writes_fallback, 2);
        assert!(!res.all_pre_skin_covered);
        assert_eq!(res.mover_tracks_zeroed, 2, "safe track 5 & 6 zeroed, sentinel track 5 skipped");

        // `read_off` (0x00) MUST remain untouched identity!
        assert_eq!(read_vec4_le(&buf, 0x00), [0.0, 0.0, 0.0, 1.0]);
        // `write_off` (0x10) received target_q!
        let wrote_q = Quat::from_array(read_vec4_le(&buf, 0x10));
        assert!(wrote_q.angle_between(target_q) < 1e-5);
        // `trans_write` (0x20) received [0.1, 0.2, 0.3, 0.0]!
        assert_eq!(read_vec4_le(&buf, 0x20), [0.1, 0.2, 0.3, 0.0]);
        // Mover tracks zeroed!
        assert_eq!(read_vec4_le(&buf, 0x40), [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(read_vec4_le(&buf, 0x50), [0.0, 0.0, 0.0, 1.0]);
        // Sentinel (0x70..0x80) and scratch (0x80..0x90) MUST be completely untouched!
        assert!(buf[sentinel_off..scratch_off].iter().all(|&b| b == 0xFF));
        assert!(buf[scratch_off..frame_size].iter().all(|&b| b == 0xCC));
        // Masks record only bone 0.
        assert_eq!(rot_mask[0], 1);
        assert_eq!(trans_mask[0], 1);
    }

    #[test]
    fn stage1_to_stage2_handoff_skips_covered_dofs_falls_through_scale_and_executes_post_facial() {
        let queue = CrSkeletonWriteQueue::new();
        let layout = CrFrameLayoutSpec::rdr2_rage8();
        let skel_ptr = 0x0000_0200_CAFE_0000usize;
        let q_spine = Quat::from_rotation_z(0.35);
        let q_jaw = Quat::from_rotation_x(-0.25);

        assert!(queue.publish_tick(42, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(5, 1),
                cr_skeleton_ptr: skel_ptr,
                expected_bone_count: 4,
                skel_scale: 1.0,
                owns_full_body_root: true,
                resolved_layers: vec![
                    // Bone 0 has rotation DOF + local_scale (scale must fall through to Stage 2!)
                    // Bone 1 has NO DOF in crFrame (must fall through completely to Stage 2!)
                    ResolvedPoseLayer {
                        layer_id: 1,
                        priority: 10,
                        mode: PoseLayerMode::Additive,
                        retarget: PoseRetargetMode::EngineLocalRaw,
                        pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                        weight: 1.0,
                        canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
                        writes: vec![
                            ResolvedBoneWrite {
                                bone_index: 0,
                                engine_bone_id: 14410,
                                local_rotation: Some([q_spine.x, q_spine.y, q_spine.z, q_spine.w]),
                                local_translation: None,
                                local_scale: Some([1.15, 1.15, 1.15]),
                                rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                                rest_local_pos: [0.0; 3],
                                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                                weight: 1.0,
                                apply_translation: false,
                            },
                            ResolvedBoneWrite {
                                bone_index: 1,
                                engine_bone_id: 14411,
                                local_rotation: Some([q_spine.x, q_spine.y, q_spine.z, q_spine.w]),
                                local_translation: None,
                                local_scale: None,
                                rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                                rest_local_pos: [0.0; 3],
                                parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                                weight: 1.0,
                                apply_translation: false,
                            },
                        ],
                    },
                    // PostFacialAndHelper layer on Bone 2 (FACIAL_jaw) MUST ALWAYS execute in Stage 2!
                    ResolvedPoseLayer {
                        layer_id: 2,
                        priority: 20,
                        mode: PoseLayerMode::Override,
                        retarget: PoseRetargetMode::EngineLocalRaw,
                        pass: CrSkeletonPassOrder::PostFacialAndHelper,
                        weight: 1.0,
                        canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
                        writes: vec![ResolvedBoneWrite {
                            bone_index: 2,
                            engine_bone_id: 46240,
                            local_rotation: Some([q_jaw.x, q_jaw.y, q_jaw.z, q_jaw.w]),
                            local_translation: None,
                            local_scale: None,
                            rest_local_rot: [0.0, 0.0, 0.0, 1.0],
                            rest_local_pos: [0.0; 3],
                            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                            weight: 1.0,
                            apply_translation: false,
                        }],
                    },
                ],
                ..Default::default()
            });
        }));

        // Build crFrame buffer where ONLY bone 0 has a valid rot slot (0x00); bone 1 points to sentinel.
        let frame_size = 0x60usize;
        let sentinel_off = frame_size - 0x20;
        let mut frame_buf = vec![0u8; frame_size];
        write_vec4_le(&mut frame_buf, 0x00, [0.0, 0.0, 0.0, 1.0]);
        frame_buf[sentinel_off..sentinel_off + 0x10].fill(0xFF);
        let mut pose_entries = vec![0u8; 4 * layout.pose_entry_stride];
        for b in 0..4 {
            let base = b * layout.pose_entry_stride;
            for f in (0..12).step_by(2) {
                write_u16_le(&mut pose_entries, base + f, sentinel_off as u16);
            }
        }
        // Give bone 0 valid rot_read=0x00, rot_write=0x00.
        write_u16_le(&mut pose_entries, 0x02, 0x00);
        write_u16_le(&mut pose_entries, 0x08, 0x00);

        // Stage 1 injection (called twice on same render frame -> second call must be a no-op!).
        let (m1, r1) = queue.try_apply_pre_expression_cr_frame(
            skel_ptr,
            4,
            &layout,
            &mut frame_buf,
            Some(&pose_entries),
            None,
            0,
        );
        assert!(m1);
        assert_eq!(r1.dofs_written, 1);
        assert!(!r1.all_pre_skin_covered);

        let (m1_dup, r1_dup) = queue.try_apply_pre_expression_cr_frame(
            skel_ptr,
            4,
            &layout,
            &mut frame_buf,
            Some(&pose_entries),
            None,
            0,
        );
        assert!(m1_dup);
        assert_eq!(r1_dup.dofs_written, 0, "second expression task on same frame must not double-apply additive");

        // Simulate RAGE FastPoseAndUpdate copying bone 0 rotation from crFrame into locals[0].
        let mut locals = [RageTransformV::IDENTITY; 4];
        locals[0].rotation = read_vec4_le(&frame_buf, 0x00);

        // Stage 2 runs:
        // - Bone 0 rotation MUST NOT be double-applied (already in locals[0] from Stage 1)!
        // - Bone 0 local_scale ([1.15; 3]) MUST be applied!
        // - Bone 1 rotation (absent in crFrame) MUST fall through and be applied!
        // - Bone 2 PostFacialAndHelper (FACIAL_jaw) MUST be applied!
        let st2 = queue.try_apply_stage2_for_transform_v_skeleton(skel_ptr, 4, true, &mut locals);
        assert!(st2.matched);
        assert!(st2.pre_expr_ran);
        assert_eq!(st2.pre_skin_written, 2, "bone 0 scale + bone 1 fallback rot");
        assert_eq!(st2.post_facial_written, 1, "bone 2 FACIAL_jaw");
        assert!(
            locals[0].rotation_quat().angle_between(q_spine) < 1e-4,
            "bone 0 additive rotation must NOT be double-applied in Stage 2"
        );
        assert!((locals[0].scale[0] - 1.15).abs() < 1e-4);
        assert!(locals[1].rotation_quat().angle_between(q_spine) < 1e-4);
        assert!(locals[2].rotation_quat().angle_between(q_jaw) < 1e-4);

        // Second Stage 1 call on the SAME script tick 42 AFTER Stage 2 cleared pre_expr_gen:
        // `pre_expr_additive_applied_tick` must block re-applying the Additive layer so it can
        // NEVER double-apply onto a persistent `crFrame::m_Buffer`!
        let (m2, r2) = queue.try_apply_pre_expression_cr_frame(
            skel_ptr,
            4,
            &layout,
            &mut frame_buf,
            Some(&pose_entries),
            None,
            0,
        );
        assert!(m2);
        assert_eq!(
            r2.dofs_written, 0,
            "same-tick Stage 1 re-invocation after Stage 2 must not double-apply additive layer"
        );
        let after_second_q = Quat::from_array(read_vec4_le(&frame_buf, 0x00));
        assert!(
            after_second_q.angle_between(q_spine) < 1e-4,
            "crFrame buffer must still hold single 1x additive delta"
        );
    }

    #[test]
    fn physics_prefix_helper_and_aux_post_facial_routing_work() {
        let prefixes: Vec<String> = DEFAULT_PHYSICS_BONE_PREFIXES
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        assert!(should_preserve_physics_bone_with_prefixes(
            "PH_CoatTail_L",
            &prefixes,
            &[],
            100
        ));
        assert!(!should_preserve_physics_bone_with_prefixes(
            "PH_CoatTail_L",
            &prefixes,
            &[100],
            100
        ));
        assert!(!should_preserve_physics_bone_with_prefixes(
            "SKEL_Spine3",
            &prefixes,
            &[],
            14413
        ));
        let custom = vec!["CUSTOM_PHYS_".to_string()];
        assert!(should_preserve_physics_bone_with_prefixes(
            "CUSTOM_PHYS_Cape01",
            &custom,
            &[],
            500
        ));
        assert!(!should_preserve_physics_bone_with_prefixes(
            "PH_CoatTail_L",
            &custom,
            &[],
            100
        ));

        assert!(is_post_facial_or_helper_bone("FACIAL_jaw"));
        assert!(is_post_facial_or_helper_bone("FB_L_Eye_000"));
        assert!(is_post_facial_or_helper_bone("MH_L_Elbow"));
        assert!(is_post_facial_or_helper_bone("RB_Neck_1"));
        assert!(is_post_facial_or_helper_bone("AUX_Chest_L"));
        assert!(!is_post_facial_or_helper_bone("SKEL_Spine3"));
    }

    /// Helper rebuilding SQT `object_transforms` from `local_transforms` and `parents`
    /// (exact mirror of retail RAGE `crSkeleton::Update`).
    fn rebuild_sqt_objects(
        parents: &[i16],
        locals: &[RageTransformV],
    ) -> Vec<RageTransformV> {
        let mut objs = vec![RageTransformV::IDENTITY; locals.len()];
        for i in 0..locals.len() {
            let p = parents[i];
            objs[i] = if p >= 0 && (p as usize) < i {
                objs[p as usize].mul(&locals[i])
            } else {
                locals[i]
            };
        }
        objs
    }

    fn object_to_world_pos(pm: &RageMat34V, obj: Vec3) -> Vec3 {
        let r = Vec3::new(pm.right[0], pm.right[1], pm.right[2]);
        let f = Vec3::new(pm.forward[0], pm.forward[1], pm.forward[2]);
        let u = Vec3::new(pm.up[0], pm.up[1], pm.up[2]);
        let pos = Vec3::new(pm.pos[0], pm.pos[1], pm.pos[2]);
        pos + r * obj.x + f * obj.y + u * obj.z
    }

    fn build_standing_biped_locals_with_rolled_bones() -> ([i16; 8], [RageTransformV; 8]) {
        // Hierarchy:
        // 0: SKEL_ROOT (-1)
        // 1: SKEL_Pelvis (0)
        // 2: SKEL_L_Thigh (1)   -- rolled bone axes mimicking retail RDR2!
        // 3: SKEL_L_Calf (2)
        // 4: SKEL_L_Foot (3)
        // 5: SKEL_R_Thigh (1)
        // 6: SKEL_R_Calf (5)
        // 7: SKEL_R_Foot (6)
        let parents: [i16; 8] = [-1, 0, 1, 2, 3, 1, 5, 6];

        // Natural standing adult biped stance (L1 ≈ 0.45m thigh, L2 ≈ 0.44m calf, L1+L2 ≈ 0.89m;
        // hip-to-foot vertical span = 0.80m -> even at ±0.11m Floss lateral swing, reach is
        // 0.808m < 0.94 * 0.89m = 0.837m, staying inside the exact-reach zone of soft-stretch IK).
        let obj_pos = [
            Vec3::new(0.0, 0.0, 0.0),      // 0: ROOT
            Vec3::new(0.0, 0.0, 0.90),     // 1: Pelvis
            Vec3::new(-0.10, 0.0, 0.88),   // 2: L_Thigh
            Vec3::new(-0.10, 0.20, 0.475), // 3: L_Calf (L1 ≈ 0.452m, knee forward +Y in RAGE)
            Vec3::new(-0.10, 0.0, 0.08),   // 4: L_Foot (L2 ≈ 0.443m)
            Vec3::new(0.10, 0.0, 0.88),    // 5: R_Thigh
            Vec3::new(0.10, 0.20, 0.475),  // 6: R_Calf
            Vec3::new(0.10, 0.0, 0.08),    // 7: R_Foot
        ];
        // Give thigh/calf/foot arbitrary non-identity RAGE rest bone-axis rolls to prove
        // parent-conjugated IK math is 100% immune to bone-axis conventions.
        let obj_rot = [
            Quat::IDENTITY,
            Quat::from_rotation_x(0.05),
            Quat::from_euler(glam::EulerRot::XYZ, 0.4, -0.7, 1.1),
            Quat::from_euler(glam::EulerRot::XYZ, -0.3, 0.9, -0.5),
            Quat::from_rotation_z(0.12), // flat level foot (horizontal yaw only, zero tilt)
            Quat::from_euler(glam::EulerRot::XYZ, -0.5, 0.6, -1.2),
            Quat::from_euler(glam::EulerRot::XYZ, 0.25, -0.8, 0.4),
            Quat::from_rotation_z(-0.12),
        ];

        let mut locals = [RageTransformV::IDENTITY; 8];
        for i in 0..8 {
            let p = parents[i];
            let (lq, lt) = if p >= 0 {
                let pq = obj_rot[p as usize];
                let pt = obj_pos[p as usize];
                (
                    (pq.conjugate() * obj_rot[i]).normalize(),
                    pq.conjugate().mul_vec3(obj_pos[i] - pt),
                )
            } else {
                (obj_rot[i], obj_pos[i])
            };
            locals[i] = RageTransformV {
                rotation: [lq.x, lq.y, lq.z, lq.w],
                translation: [lt.x, lt.y, lt.z, 0.0],
                scale: [1.0, 1.0, 1.0, 1.0],
            };
        }
        (parents, locals)
    }

    #[test]
    fn live_two_bone_ik_locks_both_feet_and_keeps_boots_flat_across_floss_pelvis_swing() {
        let (parents, base_locals) = build_standing_biped_locals_with_rolled_bones();
        let base_objs = rebuild_sqt_objects(&parents, &base_locals);

        // Non-identity world transform (rotated heading + 32m+ world coordinates like Valentine).
        let heading = Quat::from_rotation_z(1.17);
        let pm = RageMat34V::from_bone_matrix_3x4(&CrBoneMatrix3x4::from_transform_pod(
            TransformPod::from_glam(Vec3::new(-245.5, 761.25, 118.4), heading),
        ));

        // Latch BOTH standing foot world positions & flat object orientations at rest.
        let left_latched_world = object_to_world_pos(&pm, base_objs[4].translation_vec3());
        let right_latched_world = object_to_world_pos(&pm, base_objs[7].translation_vec3());
        let left_flat_obj_rot = base_objs[4].rotation_quat();
        let right_flat_obj_rot = base_objs[7].rotation_quat();

        // Knee poles placed +0.30m forward (+Y in RAGE entity space) of each knee.
        let left_pole_world =
            object_to_world_pos(&pm, base_objs[3].translation_vec3() + Vec3::new(0.0, 0.30, 0.0));
        let right_pole_world =
            object_to_world_pos(&pm, base_objs[6].translation_vec3() + Vec3::new(0.0, 0.30, 0.0));

        let pins: [Option<LiveTwoBoneIkPin>; 4] = [
            None,
            None,
            Some(LiveTwoBoneIkPin {
                upper_parent_idx: 1,
                upper_idx: 2,
                mid_idx: 3,
                end_idx: 4,
                target_world: left_latched_world.to_array(),
                pole_world: left_pole_world.to_array(),
                weight: 1.0,
                keep_end_level: true,
            }),
            Some(LiveTwoBoneIkPin {
                upper_parent_idx: 1,
                upper_idx: 5,
                mid_idx: 6,
                end_idx: 7,
                target_world: right_latched_world.to_array(),
                pole_world: right_pole_world.to_array(),
                weight: 1.0,
                keep_end_level: true,
            }),
        ];

        // Sweep full Floss lateral pelvis swing: -0.11m .. +0.11m across 9 phases.
        for step in -4..=4 {
            let sway_x = (step as f32 / 4.0) * 0.11;
            let mut locals = base_locals;
            // Shift SKEL_ROOT laterally (exact Floss hip sway without IK would slide both feet by 11 cm!).
            locals[0].translation[0] += sway_x;
            let pre_ik_objs = rebuild_sqt_objects(&parents, &locals);

            if step != 0 {
                let unpinned_err_l = (object_to_world_pos(&pm, pre_ik_objs[4].translation_vec3())
                    - left_latched_world)
                    .length();
                assert!(
                    unpinned_err_l > 0.02,
                    "sanity: without IK foot should slide with pelvis sway"
                );
            }

            let solved = apply_live_two_bone_ik_pins(&mut locals, &pre_ik_objs, &pm, &pins);
            assert_eq!(solved, 2);

            let post_ik_objs = rebuild_sqt_objects(&parents, &locals);
            let left_after_world = object_to_world_pos(&pm, post_ik_objs[4].translation_vec3());
            let right_after_world = object_to_world_pos(&pm, post_ik_objs[7].translation_vec3());

            let err_l_mm = (left_after_world - left_latched_world).length() * 1000.0;
            let err_r_mm = (right_after_world - right_latched_world).length() * 1000.0;
            assert!(
                err_l_mm < 1.5,
                "sway_x={sway_x:.3}m: left foot slid {err_l_mm:.3}mm (>= 1.5mm)"
            );
            assert!(
                err_r_mm < 1.5,
                "sway_x={sway_x:.3}m: right foot slid {err_r_mm:.3}mm (>= 1.5mm)"
            );

            // Verify keep_end_level keeps BOTH boots flat (world/object orientation unchanged).
            let rot_err_l = post_ik_objs[4]
                .rotation_quat()
                .angle_between(left_flat_obj_rot);
            let rot_err_r = post_ik_objs[7]
                .rotation_quat()
                .angle_between(right_flat_obj_rot);
            assert!(
                rot_err_l < 1e-3,
                "sway_x={sway_x:.3}m: left boot tilted by {rot_err_l:.5} rad"
            );
            assert!(
                rot_err_r < 1e-3,
                "sway_x={sway_x:.3}m: right boot tilted by {rot_err_r:.5} rad"
            );

            // Knees must stay bent forward (+Y in RAGE object space) toward pole hint.
            assert!(post_ik_objs[3].translation[1] > post_ik_objs[2].translation[1]);
            assert!(post_ik_objs[6].translation[1] > post_ik_objs[5].translation[1]);
        }
    }

    #[test]
    fn live_pelvis_offset_and_ik_handles_stairs_clamping_soft_stretch_and_snapshot_idempotency() {
        let (parents, base_locals) = build_standing_biped_locals_with_rolled_bones();
        let mut locals = base_locals;
        let pre_objs = rebuild_sqt_objects(&parents, &locals);
        let pm = RageMat34V::from_bone_matrix_3x4(&CrBoneMatrix3x4::from_transform_pod(
            TransformPod::from_glam(Vec3::new(12.0, -34.0, 5.0), Quat::from_rotation_z(-0.75)),
        ));

        // 1. Pelvis drops -0.10m on stairs; left foot stays on upper step (+0.02m), right on lower (-0.10m).
        let applied = apply_live_pelvis_offset(
            &mut locals,
            &pre_objs,
            &pm,
            0,
            -1,
            Some(([0.0, 0.0, -0.10], 1.0)),
        );
        assert!(applied);
        let after_pelvis_objs = rebuild_sqt_objects(&parents, &locals);
        let pelvis_drop = after_pelvis_objs[1].translation[2] - pre_objs[1].translation[2];
        assert!((pelvis_drop + 0.10).abs() < 1e-4, "pelvis drop={pelvis_drop}");

        let target_l = object_to_world_pos(&pm, pre_objs[4].translation_vec3() + Vec3::new(0.0, 0.0, 0.02));
        let target_r = object_to_world_pos(&pm, pre_objs[7].translation_vec3() + Vec3::new(0.0, 0.0, -0.10));
        let pole_l = object_to_world_pos(&pm, after_pelvis_objs[3].translation_vec3() + Vec3::new(0.0, 0.30, 0.0));
        let pole_r = object_to_world_pos(&pm, after_pelvis_objs[6].translation_vec3() + Vec3::new(0.0, 0.30, 0.0));
        let pins = [
            None,
            None,
            Some(LiveTwoBoneIkPin {
                upper_parent_idx: 1,
                upper_idx: 2,
                mid_idx: 3,
                end_idx: 4,
                target_world: target_l.to_array(),
                pole_world: pole_l.to_array(),
                weight: 1.0,
                keep_end_level: true,
            }),
            Some(LiveTwoBoneIkPin {
                upper_parent_idx: 1,
                upper_idx: 5,
                mid_idx: 6,
                end_idx: 7,
                target_world: target_r.to_array(),
                pole_world: pole_r.to_array(),
                weight: 1.0,
                keep_end_level: true,
            }),
        ];
        assert_eq!(apply_live_two_bone_ik_pins(&mut locals, &after_pelvis_objs, &pm, &pins), 2);
        let final_objs = rebuild_sqt_objects(&parents, &locals);
        let err_l_mm = (object_to_world_pos(&pm, final_objs[4].translation_vec3()) - target_l).length() * 1000.0;
        let err_r_mm = (object_to_world_pos(&pm, final_objs[7].translation_vec3()) - target_r).length() * 1000.0;
        assert!(err_l_mm < 1.5, "stair left foot err={err_l_mm:.3}mm");
        assert!(err_r_mm < 1.5, "stair right foot err={err_r_mm:.3}mm");

        // 2. Oversized pelvis offset clamps cleanly to MAX_SAFE_BONE_TRANSLATION_DELTA_M.
        let mut clamp_locals = base_locals;
        assert!(apply_live_pelvis_offset(
            &mut clamp_locals,
            &pre_objs,
            &pm,
            0,
            -1,
            Some(([0.0, 0.0, -5.0], 1.0)),
        ));
        let clamped_dz = (clamp_locals[0].translation[2] - base_locals[0].translation[2]).abs();
        assert!((clamped_dz - MAX_SAFE_BONE_TRANSLATION_DELTA_M).abs() < 1e-4);

        // 3. Soft-stretch reach damper prevents hyperextension snap when target is far beyond leg length.
        let mut far_locals = base_locals;
        let far_target = object_to_world_pos(&pm, pre_objs[2].translation_vec3() + Vec3::new(0.0, 0.0, -2.5));
        let far_pins = [
            None,
            None,
            Some(LiveTwoBoneIkPin {
                upper_parent_idx: 1,
                upper_idx: 2,
                mid_idx: 3,
                end_idx: 4,
                target_world: far_target.to_array(),
                pole_world: far_target.to_array(), // deliberately collinear pole!
                weight: 1.0,
                keep_end_level: true,
            }),
            None,
        ];
        assert_eq!(apply_live_two_bone_ik_pins(&mut far_locals, &pre_objs, &pm, &far_pins), 1);
        let far_objs = rebuild_sqt_objects(&parents, &far_locals);
        let l1 = (pre_objs[3].translation_vec3() - pre_objs[2].translation_vec3()).length();
        let l2 = (pre_objs[4].translation_vec3() - pre_objs[3].translation_vec3()).length();
        let actual_reach = (far_objs[4].translation_vec3() - far_objs[2].translation_vec3()).length();
        assert!(actual_reach <= (l1 + l2) * 0.993 && actual_reach >= (l1 + l2) * 0.98);
        assert!(far_locals.iter().all(RageTransformV::is_finite_valid));

        // 4. NaN targets are safely rejected without modifying local transforms.
        let mut nan_locals = base_locals;
        let nan_pins = [
            None,
            None,
            Some(LiveTwoBoneIkPin {
                upper_parent_idx: 1,
                upper_idx: 2,
                mid_idx: 3,
                end_idx: 4,
                target_world: [f32::NAN, 0.0, 0.0],
                pole_world: [0.0, 1.0, 0.0],
                weight: 1.0,
                keep_end_level: true,
            }),
            None,
        ];
        assert_eq!(apply_live_two_bone_ik_pins(&mut nan_locals, &pre_objs, &pm, &nan_pins), 0);
        assert_eq!(nan_locals, base_locals);

        // 5. Queue acquire_live_ik_snapshot & !is_fresh_pose pelvis-offset idempotency.
        let queue = CrSkeletonWriteQueue::new();
        let skel_ptr = 0x0000_0222_3333_4400usize;
        assert!(queue.publish_tick(55, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(9, 1),
                cr_skeleton_ptr: skel_ptr,
                expected_bone_count: 8,
                skel_scale: 1.0,
                live_ik_pins: pins,
                live_pelvis_offset_world: Some(([0.0, 0.0, -0.08], 1.0)),
                pelvis_bone_idx: 0,
                pelvis_parent_idx: -1,
                ..Default::default()
            });
        }));
        let snap1 = queue
            .acquire_live_ik_snapshot(skel_ptr, 8, false)
            .expect("first non-fresh lookup returns pins + pelvis");
        assert!(snap1.2.is_some());
        assert!(snap1.0[2].is_some() && snap1.0[3].is_some());

        // Second non-fresh lookup on SAME tick 55 must suppress duplicate pelvis offset while keeping IK pins!
        let snap2 = queue
            .acquire_live_ik_snapshot(skel_ptr, 8, false)
            .expect("second non-fresh lookup still returns IK pins");
        assert!(snap2.2.is_none(), "non-fresh pelvis offset must not double-apply on same tick");
        assert!(snap2.0[2].is_some() && snap2.0[3].is_some());

        // Fresh lookup (FastPoseAndUpdate) ALWAYS returns pelvis offset!
        let snap_fresh = queue
            .acquire_live_ik_snapshot(skel_ptr, 8, true)
            .expect("fresh lookup returns pins + pelvis");
        assert!(snap_fresh.2.is_some());
        assert_eq!(queue.active_readers_total(), 0);
    }

    #[test]
    fn world_to_entity_object_handles_uniform_scale_and_rotation() {
        let q = Quat::from_rotation_z(FRAC_PI_4);
        let scale = 1.25f32;
        let r = q.mul_vec3(Vec3::X) * scale;
        let f = q.mul_vec3(Vec3::Y) * scale;
        let u = q.mul_vec3(Vec3::Z) * scale;
        let pos = Vec3::new(100.0, -50.0, 22.5);
        let pm = RageMat34V {
            right: [r.x, r.y, r.z, 0.0],
            forward: [f.x, f.y, f.z, 0.0],
            up: [u.x, u.y, u.z, 0.0],
            pos: [pos.x, pos.y, pos.z, 1.0],
        };
        let expected_obj = Vec3::new(-0.35, 0.42, 0.91);
        let world_p = pos + r * expected_obj.x + f * expected_obj.y + u * expected_obj.z;
        let got_obj = world_to_entity_object(&pm, world_p);
        assert!((got_obj - expected_obj).length() < 1e-5);
    }

    #[test]
    fn live_ik_snapshot_spmc_4_worker_stress_is_tear_free_and_zero_leak() {
        let queue = Arc::new(CrSkeletonWriteQueue::new());
        let done = Arc::new(AtomicBool::new(false));
        let skel_ptr = 0x0000_0200_5555_6600usize;
        let barrier = Arc::new(std::sync::Barrier::new(5));

        let make_override = |v: f32| CrActorSkeletonOverride {
            actor: EntityHandle::new(11, 1),
            cr_skeleton_ptr: skel_ptr,
            expected_bone_count: 8,
            skel_scale: 1.0,
            live_ik_pins: [
                None,
                None,
                Some(LiveTwoBoneIkPin {
                    upper_parent_idx: 1,
                    upper_idx: 2,
                    mid_idx: 3,
                    end_idx: 4,
                    target_world: [v, v + 1.0, 0.08],
                    pole_world: [v, v + 1.3, 0.45],
                    weight: 1.0,
                    keep_end_level: true,
                }),
                Some(LiveTwoBoneIkPin {
                    upper_parent_idx: 1,
                    upper_idx: 5,
                    mid_idx: 6,
                    end_idx: 7,
                    target_world: [-v, v + 1.0, 0.08],
                    pole_world: [-v, v + 1.3, 0.45],
                    weight: 1.0,
                    keep_end_level: true,
                }),
            ],
            live_pelvis_offset_world: Some(([0.0, 0.0, -v], 1.0)),
            pelvis_bone_idx: 0,
            pelvis_parent_idx: -1,
            ..Default::default()
        };

        assert!(queue.publish_tick(1, |actors| actors.push(make_override(0.01))));

        let mut workers = Vec::new();
        for _ in 0..4 {
            let q = Arc::clone(&queue);
            let d = Arc::clone(&done);
            let b = Arc::clone(&barrier);
            workers.push(std::thread::spawn(move || {
                b.wait();
                let mut reads = 0u64;
                while !d.load(Ordering::Acquire) || reads < 200 {
                    if let Some((pins, _effs, pel, pel_idx, pel_parent)) =
                        q.acquire_live_ik_snapshot(skel_ptr, 8, true)
                    {
                        let lf = pins[2].expect("left foot pin present");
                        let rf = pins[3].expect("right foot pin present");
                        let (pel_delta, pel_w) = pel.expect("pelvis offset present");
                        assert_eq!(pel_idx, 0);
                        assert_eq!(pel_parent, -1);
                        assert_eq!(pel_w, 1.0);
                        // All fields must come atomically from the same tick (zero tearing!).
                        assert_eq!(lf.target_world[0], -rf.target_world[0]);
                        assert_eq!(lf.target_world[1], rf.target_world[1]);
                        assert_eq!(pel_delta[2], -lf.target_world[0]);
                        reads += 1;
                    }
                }
                assert!(reads >= 200);
            }));
        }

        barrier.wait();
        for tick in 2..=4_000u64 {
            let v = ((tick % 200) as f32 + 1.0) * 0.001;
            assert!(queue.publish_tick(tick, |actors| actors.push(make_override(v))));
        }
        done.store(true, Ordering::Release);
        for w in workers {
            w.join().expect("worker completed cleanly");
        }
        assert_eq!(queue.active_readers_total(), 0);
    }

    #[test]
    fn detect_canon_to_rest_obj_rot_handles_cardinals_custom_rigs_and_fallbacks() {
        let r_z_pi = Quat::from_rotation_z(core::f32::consts::PI);

        // 1) Retail RDR2 `-Y`-forward rest pose: L_UpperArm = +X, R_UpperArm = -X -> Identity (0 deg).
        let q_rdr2 = detect_canon_to_rest_obj_rot(
            Vec3::new(0.20, 0.0, 1.46),
            Vec3::new(-0.20, 0.0, 1.46),
        );
        assert!(
            q_rdr2.angle_between(Quat::IDENTITY) < 1e-5,
            "RDR2 -Y forward rest shoulders must detect 0 deg, got {q_rdr2:?}"
        );

        // Slight shoulder asymmetry (~10 deg) still snaps cleanly to 0 deg cardinal.
        let q_rdr2_asym = detect_canon_to_rest_obj_rot(
            Vec3::new(0.20, 0.03, 1.46),
            Vec3::new(-0.20, -0.02, 1.46),
        );
        assert!(q_rdr2_asym.angle_between(Quat::IDENTITY) < 1e-5);

        // 2) `+Y`-forward rest pose: L_UpperArm = -X, R_UpperArm = +X -> R_z(PI) (180 deg).
        let q_plus_y = detect_canon_to_rest_obj_rot(
            Vec3::new(-0.20, 0.0, 1.46),
            Vec3::new(0.20, 0.0, 1.46),
        );
        assert!(
            q_plus_y.angle_between(r_z_pi) < 1e-5,
            "+Y forward rest shoulders must detect 180 deg, got {q_plus_y:?}"
        );

        // 3) `+X`-forward custom rig: L_UpperArm = +Y, R_UpperArm = -Y -> R_z(+90 deg).
        let q_plus_90 = detect_canon_to_rest_obj_rot(
            Vec3::new(0.0, 0.20, 1.46),
            Vec3::new(0.0, -0.20, 1.46),
        );
        let exp_plus_90 = Quat::from_rotation_z(FRAC_PI_2);
        assert!(
            q_plus_90.dot(exp_plus_90).abs() > 1.0 - 1e-5
                && q_plus_90.angle_between(exp_plus_90) < 1e-3,
            "+X forward rig must detect +90 deg, got {q_plus_90:?}"
        );

        // 4) `-X`-forward custom rig: L_UpperArm = -Y, R_UpperArm = +Y -> R_z(-90 deg).
        let q_minus_90 = detect_canon_to_rest_obj_rot(
            Vec3::new(0.0, -0.20, 1.46),
            Vec3::new(0.0, 0.20, 1.46),
        );
        let exp_minus_90 = Quat::from_rotation_z(-FRAC_PI_2);
        assert!(
            q_minus_90.dot(exp_minus_90).abs() > 1.0 - 1e-5
                && q_minus_90.angle_between(exp_minus_90) < 1e-3,
            "-X forward rig must detect -90 deg, got {q_minus_90:?}"
        );

        // 5) Safe fallbacks: non-finite inputs or XY separation < 0.05m -> R_z(PI).
        for (l, r) in [
            (Vec3::new(f32::NAN, 0.0, 1.46), Vec3::new(-0.20, 0.0, 1.46)),
            (Vec3::new(0.20, 0.0, 1.46), Vec3::new(f32::INFINITY, 0.0, 1.46)),
            (Vec3::new(0.02, 0.0, 1.46), Vec3::new(-0.02, 0.0, 1.46)),
            (Vec3::ZERO, Vec3::ZERO),
        ] {
            let q = detect_canon_to_rest_obj_rot(l, r);
            assert!(
                q.angle_between(r_z_pi) < 1e-5,
                "degenerate ({l:?}, {r:?}) must fall back to R_z(PI), got {q:?}"
            );
        }

        // 6) Verify canonical_*_to_rest_obj_delta backward compatibility with R_z(PI) & zero/NaN fallback.
        let sample_q = Quat::from_euler(glam::EulerRot::XYZ, 0.35, -0.6, 0.25);
        let sample_v = [0.12, -0.08, 0.05];
        let legacy_q = canonical_quat_to_rage_obj_delta(sample_q.to_array()).unwrap();
        let legacy_v = canonical_vec_to_rage_obj_delta(sample_v).unwrap();
        for align in [
            Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT),
            Quat::from_xyzw(0.0, 0.0, 0.0, 0.0),
            Quat::from_xyzw(f32::NAN, 0.0, 0.0, 1.0),
        ] {
            let got_q = canonical_quat_to_rest_obj_delta(sample_q.to_array(), align).unwrap();
            let got_v = canonical_vec_to_rest_obj_delta(sample_v, align).unwrap();
            assert!(got_q.angle_between(legacy_q) < 1e-5);
            assert!((got_v - legacy_v).length() < 1e-5);
        }
    }

    #[test]
    fn canonical_limb_retargeting_matches_anatomy_on_both_minus_y_and_plus_y_rest_skeletons() {
        // Test `-Y`-forward (RDR2: 0 deg), `+Y`-forward (180 deg), and `+X`-forward (+90 deg)
        // rest skeletons with non-identity rolled RAGE bone axes!
        let cases = [
            ("rdr2_minus_y_forward_0deg", 0.0_f32),
            ("plus_y_forward_180deg", core::f32::consts::PI),
            ("custom_plus_x_forward_90deg", FRAC_PI_2),
        ];

        // Hierarchy:
        // 0: SKEL_ROOT (-1)
        // 1: SKEL_Pelvis (0)
        // 2: SKEL_Spine2 (1)
        // 3: SKEL_L_UpperArm (2) -> 4: SKEL_L_Forearm (3)
        // 5: SKEL_R_UpperArm (2) -> 6: SKEL_R_Forearm (5)
        // 7: SKEL_L_Thigh (1)    -> 8: SKEL_L_Calf (7) -> 9: SKEL_L_Foot (8)
        let parents: [i16; 10] = [-1, 0, 1, 2, 3, 2, 5, 1, 7, 8];
        let canon_positions = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 0.95),
            Vec3::new(0.0, 0.0, 1.41),
            Vec3::new(0.20, 0.0, 1.46),
            Vec3::new(0.50, 0.0, 1.46),
            Vec3::new(-0.20, 0.0, 1.46),
            Vec3::new(-0.50, 0.0, 1.46),
            Vec3::new(0.10, 0.0, 0.90),
            Vec3::new(0.10, 0.0, 0.45),
            Vec3::new(0.10, 0.0, 0.05),
        ];
        // Arbitrary non-identity rest bone-axis rolls mirroring retail RAGE crSkeletonData.
        let rolled_obj_rots = [
            Quat::IDENTITY,
            Quat::from_euler(glam::EulerRot::XYZ, 0.25, -0.4, 0.7),
            Quat::from_euler(glam::EulerRot::XYZ, -0.5, 0.6, -0.3),
            Quat::from_euler(glam::EulerRot::XYZ, 1.2, -0.8, 0.45),
            Quat::from_euler(glam::EulerRot::XYZ, -0.7, 0.9, -1.1),
            Quat::from_euler(glam::EulerRot::XYZ, -1.1, 0.7, -0.5),
            Quat::from_euler(glam::EulerRot::XYZ, 0.8, -0.6, 1.3),
            Quat::from_euler(glam::EulerRot::XYZ, 0.4, -0.7, 1.1),
            Quat::from_euler(glam::EulerRot::XYZ, -0.3, 0.9, -0.5),
            Quat::from_euler(glam::EulerRot::XYZ, 0.1, -0.2, 0.3),
        ];

        for (label, rest_yaw) in cases {
            let q_facing = Quat::from_rotation_z(rest_yaw);
            let rest_left = q_facing.mul_vec3(Vec3::X).normalize();
            let rest_forward = q_facing.mul_vec3(-Vec3::Y).normalize();

            let rest_pos_obj: Vec<Vec3> = canon_positions
                .iter()
                .map(|&p| q_facing.mul_vec3(p))
                .collect();

            let mut rest_bones: Vec<LiveRestBone> = (0..10)
                .map(|i| {
                    let p = parents[i];
                    let (def_rot, def_pos) = if p >= 0 {
                        let pq = rolled_obj_rots[p as usize];
                        let pt = rest_pos_obj[p as usize];
                        (
                            (pq.conjugate() * rolled_obj_rots[i]).normalize(),
                            pq.conjugate().mul_vec3(rest_pos_obj[i] - pt),
                        )
                    } else {
                        (rolled_obj_rots[i], rest_pos_obj[i])
                    };
                    LiveRestBone {
                        bone_index: i as u16,
                        engine_bone_id: 1000 + i as u16,
                        parent_index: p,
                        name: format!("BONE_{i}"),
                        default_rot: def_rot.to_array(),
                        default_pos: def_pos.to_array(),
                        rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                        parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                        retarget_rest_local_rot: def_rot.to_array(),
                        retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                        retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
                    }
                })
                .collect();

            compute_live_rest_object_rotations(&mut rest_bones, &[(0, 10, None)]);
            let computed_rest_positions =
                compute_live_rest_object_positions(&rest_bones, &[(0, 10, None)]);
            let detected_align = detect_canon_to_rest_obj_rot(
                Vec3::from_array(computed_rest_positions[3]),
                Vec3::from_array(computed_rest_positions[5]),
            );
            assert!(
                detected_align.dot(q_facing).abs() > 1.0 - 1e-5
                    && detected_align.angle_between(q_facing) < 1e-3,
                "{label}: detected align {detected_align:?} != expected {q_facing:?}"
            );

            let base_locals: Vec<RageTransformV> = rest_bones
                .iter()
                .map(|b| RageTransformV {
                    rotation: b.default_rot,
                    translation: [b.default_pos[0], b.default_pos[1], b.default_pos[2], 0.0],
                    scale: [1.0, 1.0, 1.0, 1.0],
                })
                .collect();

            let mk_write = |idx: usize, rot: Option<Quat>, trans: Option<[f32; 3]>| ResolvedBoneWrite {
                bone_index: idx as u16,
                engine_bone_id: rest_bones[idx].engine_bone_id,
                local_rotation: rot.map(|q| q.to_array()),
                local_translation: trans,
                local_scale: None,
                rest_local_rot: rest_bones[idx].default_rot,
                rest_local_pos: rest_bones[idx].default_pos,
                parent_rest_obj_rot: rest_bones[idx].parent_rest_obj_rot,
                weight: 1.0,
                apply_translation: trans.is_some(),
            };

            for mode in [PoseLayerMode::Override, PoseLayerMode::Additive] {
                // (a) Arms lowered + Thigh forward + Pelvis shifted +0.12m Left.
                let mut locals = base_locals.clone();
                let layers = [ResolvedPoseLayer {
                    layer_id: 1,
                    priority: 10,
                    mode,
                    retarget: PoseRetargetMode::CanonicalDelta,
                    pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                    weight: 1.0,
                    canon_to_rest_obj_rot: detected_align.to_array(),
                    writes: vec![
                        mk_write(1, None, Some([0.12, 0.0, 0.0])),
                        mk_write(3, Some(Quat::from_rotation_y(FRAC_PI_2)), None),
                        mk_write(5, Some(Quat::from_rotation_y(-FRAC_PI_2)), None),
                        mk_write(7, Some(Quat::from_rotation_x(-30.0_f32.to_radians())), None),
                    ],
                }];
                let written = apply_resolved_pose_layers_to_transform_v(
                    &layers,
                    CrSkeletonPassOrder::PostAnimPreSkinning,
                    1.0,
                    false,
                    &mut locals,
                );
                assert_eq!(written, 4);
                let objs = rebuild_sqt_objects(&parents, &locals);

                // Left Arm lowered straight DOWN `(0, 0, -1)`.
                let l_arm_dir =
                    (objs[4].translation_vec3() - objs[3].translation_vec3()).normalize();
                assert!(
                    (l_arm_dir - Vec3::NEG_Z).length() < 1e-4,
                    "{label}/{mode:?}: L_UpperArm R_y(+90) must point (0,0,-1), got {l_arm_dir:?}"
                );

                // Right Arm lowered straight DOWN `(0, 0, -1)`.
                let r_arm_dir =
                    (objs[6].translation_vec3() - objs[5].translation_vec3()).normalize();
                assert!(
                    (r_arm_dir - Vec3::NEG_Z).length() < 1e-4,
                    "{label}/{mode:?}: R_UpperArm R_y(-90) must point (0,0,-1), got {r_arm_dir:?}"
                );

                // Left Thigh swings FORWARD (`+sin(30 deg) = +0.5` along rest_forward).
                let thigh_dir =
                    (objs[8].translation_vec3() - objs[7].translation_vec3()).normalize();
                let thigh_fwd = thigh_dir.dot(rest_forward);
                assert!(
                    (thigh_fwd - 0.5).abs() < 1e-4 && thigh_dir.z < -0.85,
                    "{label}/{mode:?}: L_Thigh R_x(-30) must swing FORWARD (+0.5), got fwd={thigh_fwd:.4} dir={thigh_dir:?}"
                );

                // Pelvis shifts +0.12m toward character's LEFT (`L_UpperArm` side).
                let pelvis_disp = objs[1].translation_vec3() - rest_pos_obj[1];
                assert!(
                    (pelvis_disp - rest_left * 0.12).length() < 1e-4,
                    "{label}/{mode:?}: Pelvis +0.12m X must shift toward L_UpperArm ({:?}), got {pelvis_disp:?}",
                    rest_left * 0.12
                );

                // (b) Knee bend: `R_x(+30 deg)` on `SKEL_L_Calf` bends calf BACKWARD (`-0.5` along rest_forward).
                let mut knee_locals = base_locals.clone();
                let knee_layers = [ResolvedPoseLayer {
                    layer_id: 2,
                    priority: 10,
                    mode,
                    retarget: PoseRetargetMode::CanonicalDelta,
                    pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                    weight: 1.0,
                    canon_to_rest_obj_rot: detected_align.to_array(),
                    writes: vec![mk_write(
                        8,
                        Some(Quat::from_rotation_x(30.0_f32.to_radians())),
                        None,
                    )],
                }];
                apply_resolved_pose_layers_to_transform_v(
                    &knee_layers,
                    CrSkeletonPassOrder::PostAnimPreSkinning,
                    1.0,
                    false,
                    &mut knee_locals,
                );
                let knee_objs = rebuild_sqt_objects(&parents, &knee_locals);
                let calf_dir =
                    (knee_objs[9].translation_vec3() - knee_objs[8].translation_vec3()).normalize();
                let calf_fwd = calf_dir.dot(rest_forward);
                assert!(
                    (calf_fwd + 0.5).abs() < 1e-4 && calf_dir.z < -0.85,
                    "{label}/{mode:?}: L_Calf R_x(+30) must bend BACKWARD (-0.5), got fwd={calf_fwd:.4} dir={calf_dir:?}"
                );
            }
        }
    }

    #[test]
    fn stage1_cr_frame_and_stage2_transform_v_honor_canon_to_rest_obj_rot_identically() {
        let layout = CrFrameLayoutSpec::rdr2_rage8();
        let parent_rest_obj = Quat::from_euler(glam::EulerRot::XYZ, 0.35, -0.55, 0.8);
        let rest_local_rot = Quat::from_euler(glam::EulerRot::XYZ, -0.25, 0.4, -0.6);
        let rest_local_pos = [0.05, -0.02, 0.95];
        let initial_rot = Quat::from_euler(glam::EulerRot::XYZ, 0.1, -0.15, 0.2);
        let initial_pos = [0.04, -0.01, 0.94];
        let canon_rot = Quat::from_rotation_y(FRAC_PI_2);
        let canon_trans = [0.12, -0.05, 0.03];

        let run_both = |align: [f32; 4], mode: PoseLayerMode| -> (Quat, Vec3) {
            let layers = [ResolvedPoseLayer {
                layer_id: 7,
                priority: 10,
                mode,
                retarget: PoseRetargetMode::CanonicalDelta,
                pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                weight: 0.85,
                canon_to_rest_obj_rot: align,
                writes: vec![ResolvedBoneWrite {
                    bone_index: 0,
                    engine_bone_id: 37873,
                    local_rotation: Some(canon_rot.to_array()),
                    local_translation: Some(canon_trans),
                    local_scale: None,
                    rest_local_rot: rest_local_rot.to_array(),
                    rest_local_pos,
                    parent_rest_obj_rot: parent_rest_obj.to_array(),
                    weight: 1.0,
                    apply_translation: true,
                }],
            }];

            // Stage 1: pre-expression `crFrame::m_Buffer`
            let frame_size = 0x60usize;
            let sentinel_off = frame_size - 0x20;
            let mut buf = vec![0u8; frame_size];
            buf[sentinel_off..sentinel_off + 0x10].fill(0xFF);
            write_vec4_le(&mut buf, 0x00, [initial_pos[0], initial_pos[1], initial_pos[2], 0.0]);
            write_vec4_le(&mut buf, 0x10, initial_rot.to_array());
            let mut pose_entries = vec![0u8; layout.pose_entry_stride];
            write_u16_le(&mut pose_entries, 0x00, 0x00); // trans_read
            write_u16_le(&mut pose_entries, 0x02, 0x10); // rot_read
            write_u16_le(&mut pose_entries, 0x04, sentinel_off as u16);
            write_u16_le(&mut pose_entries, 0x06, 0x00); // trans_write
            write_u16_le(&mut pose_entries, 0x08, 0x10); // rot_write
            write_u16_le(&mut pose_entries, 0x0A, sentinel_off as u16);

            let mut rot_mask = [0u64; STAGE1_BONE_MASK_WORDS];
            let mut trans_mask = [0u64; STAGE1_BONE_MASK_WORDS];
            let res = apply_resolved_pose_layers_to_cr_frame_buffer(
                &layers,
                1.0,
                false,
                false,
                &layout,
                &mut buf,
                Some(&pose_entries),
                None,
                0,
                &mut rot_mask,
                &mut trans_mask,
            );
            assert_eq!(res.dofs_written, 2);
            let s1_pos = Vec3::from_slice(&read_vec4_le(&buf, 0x00)[..3]);
            let s1_rot = Quat::from_array(read_vec4_le(&buf, 0x10));

            // Stage 2: `RageTransformV` local buffer
            let mut locals = [RageTransformV {
                rotation: initial_rot.to_array(),
                translation: [initial_pos[0], initial_pos[1], initial_pos[2], 0.0],
                scale: [1.0, 1.0, 1.0, 1.0],
            }];
            let written = apply_resolved_pose_layers_to_transform_v(
                &layers,
                CrSkeletonPassOrder::PostAnimPreSkinning,
                1.0,
                false,
                &mut locals,
            );
            assert_eq!(written, 1);
            let s2_pos = locals[0].translation_vec3();
            let s2_rot = locals[0].rotation_quat();

            assert!(
                s1_rot.angle_between(s2_rot) < 1e-5,
                "Stage 1 & Stage 2 rotations diverged for align={align:?} mode={mode:?}"
            );
            assert!(
                (s1_pos - s2_pos).length() < 1e-5,
                "Stage 1 & Stage 2 translations diverged for align={align:?} mode={mode:?}"
            );
            (s2_rot, s2_pos)
        };

        for mode in [PoseLayerMode::Override, PoseLayerMode::Additive] {
            let (rot_0, pos_0) = run_both([0.0, 0.0, 0.0, 1.0], mode);
            let (rot_180, pos_180) = run_both(DEFAULT_CANON_TO_REST_OBJ_ROT, mode);
            let (rot_zero_fallback, pos_zero_fallback) = run_both([0.0, 0.0, 0.0, 0.0], mode);
            let (rot_90, pos_90) = run_both(Quat::from_rotation_z(FRAC_PI_2).to_array(), mode);

            // Zero/uninitialized must safely fall back to R_z(PI).
            assert!(rot_zero_fallback.angle_between(rot_180) < 1e-5);
            assert!((pos_zero_fallback - pos_180).length() < 1e-5);

            // 0 deg, 180 deg, and +90 deg alignments must produce distinct bone poses!
            assert!(rot_0.angle_between(rot_180) > 0.5);
            assert!((pos_0 - pos_180).length() > 0.10);
            assert!(rot_90.angle_between(rot_0) > 0.5);
            assert!((pos_90 - pos_0).length() > 0.05);
        }
    }

    #[test]
    #[allow(clippy::approx_constant)]
    fn arthur_rdr2_real_captured_skeleton_tpose_retarget_floss_and_stage1_idempotency() {
        // Construct Arthur's exact retail RDR2 (`ped=64514`) arm + leg skeleton using the real
        // captured `crSkeletonData` `default_rot` & `default_pos` values:
        // - `SKEL_ROOT`: rest `R_z(180 deg)`, live `IDENTITY`
        // - `SKEL_Pelvis`: `[0, 0.707107, 0, 0.707107]`
        // - `L/R_UpperArm`: ~39.3 deg down + ~20 deg forward A-pose
        // - `L/R_Forearm`: ~28.5 deg bent rest elbows
        // - `L/R_Thigh`, `L/R_Calf`, `L/R_Foot`: real captured rest poses & bone lengths
        const IDX_ROOT: usize = 0;
        const IDX_PELVIS: usize = 1;
        const IDX_L_THIGH: usize = 2;
        const IDX_L_CALF: usize = 3;
        const IDX_L_FOOT: usize = 4;
        const IDX_R_THIGH: usize = 5;
        const IDX_R_CALF: usize = 6;
        const IDX_R_FOOT: usize = 7;
        const IDX_SPINE2: usize = 8;
        const IDX_L_CLAVICLE: usize = 9;
        const IDX_L_UPPER_ARM: usize = 10;
        const IDX_L_FOREARM: usize = 11;
        const IDX_L_HAND: usize = 12;
        const IDX_R_CLAVICLE: usize = 13;
        const IDX_R_UPPER_ARM: usize = 14;
        const IDX_R_FOREARM: usize = 15;
        const IDX_R_HAND: usize = 16;

        let mk = |idx: usize, parent: i16, name: &str, rot: [f32; 4], pos: [f32; 3]| LiveRestBone {
            bone_index: idx as u16,
            engine_bone_id: 1000 + idx as u16,
            parent_index: parent,
            name: name.to_string(),
            default_rot: rot,
            default_pos: pos,
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: rot,
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };

        let mut bones = vec![
            mk(IDX_ROOT, -1, "SKEL_ROOT", [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0]),
            mk(IDX_PELVIS, 0, "SKEL_Pelvis", [0.0, 0.707107, 0.0, 0.707107], [0.0, 0.0, 0.95]),
            mk(IDX_L_THIGH, 1, "SKEL_L_Thigh", [-0.023463, 0.038811, -0.035914, 0.998325], [0.093760, 0.020451, -0.092932]),
            mk(IDX_L_CALF, 2, "SKEL_L_Calf", [-0.000004, 0.000001, -0.008382, 0.999965], [0.44557348, 0.0, 0.0]),
            mk(IDX_L_FOOT, 3, "SKEL_L_Foot", [-0.018394, -0.035174, 0.588076, 0.807831], [0.42430368, 0.0, 0.0]),
            mk(IDX_R_THIGH, 1, "SKEL_R_Thigh", [0.023465, -0.038811, -0.035914, 0.998325], [0.093760, 0.020451, 0.092933]),
            mk(IDX_R_CALF, 5, "SKEL_R_Calf", [0.000001, -0.000001, -0.008382, 0.999965], [0.4455622, 0.0, 0.0]),
            mk(IDX_R_FOOT, 6, "SKEL_R_Foot", [0.018394, 0.035174, 0.588076, 0.807831], [0.4243164, 0.0, 0.0]),
            // Spine2 cancels SKEL_ROOT's R_z(180 deg) so clavicles sit in -Y-forward rest object space.
            mk(IDX_SPINE2, 0, "SKEL_Spine2", [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 1.40]),
            // L_Clavicle: local +X = +X (Left), +Y = -Y (Forward), +Z = -Z (Down) -> R_x(180 deg).
            mk(IDX_L_CLAVICLE, 8, "SKEL_L_Clavicle", [1.0, 0.0, 0.0, 0.0], [0.05, 0.0, 0.05]),
            mk(IDX_L_UPPER_ARM, 9, "SKEL_L_UpperArm", [0.002053, -0.325861, 0.148025, 0.933755], [0.15, 0.0, 0.0]),
            mk(IDX_L_FOREARM, 10, "SKEL_L_Forearm", [-0.009861, -0.026928, 0.244864, 0.969133], [0.2995225, 0.0, 0.0]),
            mk(IDX_L_HAND, 11, "SKEL_L_Hand", [0.0, 0.0, 0.0, 1.0], [0.25878483, 0.0, 0.0]),
            // R_Clavicle: local +X = -X (Right), +Y = -Y (Forward), +Z = +Z (Up) -> R_z(180 deg).
            mk(IDX_R_CLAVICLE, 8, "SKEL_R_Clavicle", [0.0, 0.0, 1.0, 0.0], [-0.05, 0.0, 0.05]),
            mk(IDX_R_UPPER_ARM, 13, "SKEL_R_UpperArm", [-0.002051, 0.325869, 0.148016, 0.933754], [0.15, 0.0, 0.0]),
            mk(IDX_R_FOREARM, 14, "SKEL_R_Forearm", [0.009859, 0.026925, 0.244865, 0.969133], [0.29952362, 0.0, 0.0]),
            mk(IDX_R_HAND, 15, "SKEL_R_Hand", [0.0, 0.0, 0.0, 1.0], [0.25878355, 0.0, 0.0]),
        ];
        let parents: Vec<i16> = bones.iter().map(|b| b.parent_index).collect();
        let sub_spans = [(0usize, bones.len(), None)];

        compute_live_rest_object_rotations(&mut bones, &sub_spans);
        let rest_positions = compute_live_rest_object_positions(&bones, &sub_spans);
        let q_align = detect_canon_to_rest_obj_rot(
            Vec3::from_array(rest_positions[IDX_L_UPPER_ARM]),
            Vec3::from_array(rest_positions[IDX_R_UPPER_ARM]),
        );
        assert!(
            q_align.angle_between(Quat::IDENTITY) < 1e-4,
            "Arthur -Y-forward crSkeletonData rest pose must detect 0 deg Identity alignment"
        );

        let limb_targets = [
            ResolvedRetargetLimbTarget {
                bone_index: IDX_L_UPPER_ARM as u16,
                child_index: IDX_L_FOREARM as u16,
                canonical_dir: [1.0, 0.0, 0.0],
                child_is_world_level: false,
            },
            ResolvedRetargetLimbTarget {
                bone_index: IDX_L_FOREARM as u16,
                child_index: IDX_L_HAND as u16,
                canonical_dir: [1.0, 0.0, 0.0],
                child_is_world_level: false,
            },
            ResolvedRetargetLimbTarget {
                bone_index: IDX_R_UPPER_ARM as u16,
                child_index: IDX_R_FOREARM as u16,
                canonical_dir: [-1.0, 0.0, 0.0],
                child_is_world_level: false,
            },
            ResolvedRetargetLimbTarget {
                bone_index: IDX_R_FOREARM as u16,
                child_index: IDX_R_HAND as u16,
                canonical_dir: [-1.0, 0.0, 0.0],
                child_is_world_level: false,
            },
            ResolvedRetargetLimbTarget {
                bone_index: IDX_L_THIGH as u16,
                child_index: IDX_L_CALF as u16,
                canonical_dir: [0.0, 0.0, -1.0],
                child_is_world_level: false,
            },
            ResolvedRetargetLimbTarget {
                bone_index: IDX_L_CALF as u16,
                child_index: IDX_L_FOOT as u16,
                canonical_dir: [0.0, 0.0, -1.0],
                child_is_world_level: true,
            },
            ResolvedRetargetLimbTarget {
                bone_index: IDX_R_THIGH as u16,
                child_index: IDX_R_CALF as u16,
                canonical_dir: [0.0, 0.0, -1.0],
                child_is_world_level: false,
            },
            ResolvedRetargetLimbTarget {
                bone_index: IDX_R_CALF as u16,
                child_index: IDX_R_FOOT as u16,
                canonical_dir: [0.0, 0.0, -1.0],
                child_is_world_level: true,
            },
        ];
        compute_live_tpose_retarget_frames(
            &mut bones,
            &sub_spans,
            q_align,
            &limb_targets,
            (0.02 * 0.95_f32).max(1e-3),
        );

        // Build live RDR2 local transforms where `SKEL_ROOT` live rotation is `IDENTITY`
        // (while `crSkeletonData` rest `default_rot` was `R_z(180 deg)`), so live entity space
        // faces `+Y` forward, `-X` left, `+X` right, `+Z` up!
        let make_live_locals = |bones: &[LiveRestBone]| -> Vec<RageTransformV> {
            bones
                .iter()
                .enumerate()
                .map(|(i, b)| RageTransformV {
                    rotation: if i == IDX_ROOT {
                        [0.0, 0.0, 0.0, 1.0]
                    } else {
                        b.default_rot
                    },
                    translation: [b.default_pos[0], b.default_pos[1], b.default_pos[2], 0.0],
                    scale: [1.0, 1.0, 1.0, 1.0],
                })
                .collect()
        };

        let mk_retarget_write = |idx: usize, q_canon: Quat, use_tpose: bool| ResolvedBoneWrite {
            bone_index: idx as u16,
            engine_bone_id: bones[idx].engine_bone_id,
            local_rotation: Some(q_canon.to_array()),
            local_translation: None,
            local_scale: None,
            rest_local_rot: if use_tpose {
                bones[idx].retarget_rest_local_rot
            } else {
                bones[idx].default_rot
            },
            rest_local_pos: bones[idx].default_pos,
            parent_rest_obj_rot: if use_tpose {
                bones[idx].retarget_parent_rest_obj_rot
            } else {
                bones[idx].parent_rest_obj_rot
            },
            weight: 1.0,
            apply_translation: false,
        };

        let deg_err = |a: Vec3, b: Vec3| -> f32 {
            a.normalize().dot(b.normalize()).clamp(-1.0, 1.0).acos().to_degrees()
        };

        // (a) Feeding `Q_delta_canon = IDENTITY` must produce exact horizontal ±X arms
        // (0 deg drop, 0 deg elbow bend) and exact vertical -Z legs in live entity space (< 1 deg)!
        let mut id_locals = make_live_locals(&bones);
        let id_layer = [ResolvedPoseLayer {
            layer_id: 10,
            priority: 10,
            mode: PoseLayerMode::Override,
            retarget: PoseRetargetMode::CanonicalDelta,
            pass: CrSkeletonPassOrder::PostAnimPreSkinning,
            weight: 1.0,
            canon_to_rest_obj_rot: q_align.to_array(),
            writes: [
                IDX_L_UPPER_ARM,
                IDX_L_FOREARM,
                IDX_L_HAND,
                IDX_R_UPPER_ARM,
                IDX_R_FOREARM,
                IDX_R_HAND,
                IDX_L_THIGH,
                IDX_L_CALF,
                IDX_L_FOOT,
                IDX_R_THIGH,
                IDX_R_CALF,
                IDX_R_FOOT,
            ]
            .into_iter()
            .map(|idx| mk_retarget_write(idx, Quat::IDENTITY, true))
            .collect(),
        }];
        apply_resolved_pose_layers_to_transform_v(
            &id_layer,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            1.0,
            false,
            &mut id_locals,
        );
        let id_objs = rebuild_sqt_objects(&parents, &id_locals);

        let l_ua_dir = (id_objs[IDX_L_FOREARM].translation_vec3() - id_objs[IDX_L_UPPER_ARM].translation_vec3()).normalize();
        let l_fa_dir = (id_objs[IDX_L_HAND].translation_vec3() - id_objs[IDX_L_FOREARM].translation_vec3()).normalize();
        let r_ua_dir = (id_objs[IDX_R_FOREARM].translation_vec3() - id_objs[IDX_R_UPPER_ARM].translation_vec3()).normalize();
        let r_fa_dir = (id_objs[IDX_R_HAND].translation_vec3() - id_objs[IDX_R_FOREARM].translation_vec3()).normalize();
        let l_th_dir = (id_objs[IDX_L_CALF].translation_vec3() - id_objs[IDX_L_THIGH].translation_vec3()).normalize();
        let l_ca_dir = (id_objs[IDX_L_FOOT].translation_vec3() - id_objs[IDX_L_CALF].translation_vec3()).normalize();
        let r_th_dir = (id_objs[IDX_R_CALF].translation_vec3() - id_objs[IDX_R_THIGH].translation_vec3()).normalize();
        let r_ca_dir = (id_objs[IDX_R_FOOT].translation_vec3() - id_objs[IDX_R_CALF].translation_vec3()).normalize();

        assert!(deg_err(l_ua_dir, Vec3::NEG_X) < 1.0, "L_UpperArm T-pose error: {l_ua_dir:?}");
        assert!(deg_err(l_fa_dir, Vec3::NEG_X) < 1.0, "L_Forearm T-pose error: {l_fa_dir:?}");
        assert!(deg_err(r_ua_dir, Vec3::X) < 1.0, "R_UpperArm T-pose error: {r_ua_dir:?}");
        assert!(deg_err(r_fa_dir, Vec3::X) < 1.0, "R_Forearm T-pose error: {r_fa_dir:?}");
        assert!(deg_err(l_th_dir, Vec3::NEG_Z) < 1.0, "L_Thigh T-pose error: {l_th_dir:?}");
        assert!(deg_err(l_ca_dir, Vec3::NEG_Z) < 1.0, "L_Calf T-pose error: {l_ca_dir:?}");
        assert!(deg_err(r_th_dir, Vec3::NEG_Z) < 1.0, "R_Thigh T-pose error: {r_th_dir:?}");
        assert!(deg_err(r_ca_dir, Vec3::NEG_Z) < 1.0, "R_Calf T-pose error: {r_ca_dir:?}");

        // (b) Canonical Floss arm deltas:
        // - `f24`: L_UpperArm straight down `-Z` (`R_y(+90 deg)` in canonical space) + straight elbow (`I`).
        //   Verify WITHOUT T-pose retargeting, Arthur's 39.3 deg A-pose over-rotates into his chest (+X),
        //   while WITH T-pose retargeting, BOTH upper arm and forearm hang cleanly along `(0, 0, -1)`!
        let q_f24_u = Quat::from_rotation_y(FRAC_PI_2);
        let q_f24_f = Quat::IDENTITY;

        let mut buggy_f24 = make_live_locals(&bones);
        let buggy_layer = [ResolvedPoseLayer {
            layer_id: 11,
            priority: 10,
            mode: PoseLayerMode::Override,
            retarget: PoseRetargetMode::CanonicalDelta,
            pass: CrSkeletonPassOrder::PostAnimPreSkinning,
            weight: 1.0,
            canon_to_rest_obj_rot: q_align.to_array(),
            writes: vec![
                mk_retarget_write(IDX_L_UPPER_ARM, q_f24_u, false),
                mk_retarget_write(IDX_L_FOREARM, q_f24_f, false),
            ],
        }];
        apply_resolved_pose_layers_to_transform_v(
            &buggy_layer,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            1.0,
            false,
            &mut buggy_f24,
        );
        let buggy_objs = rebuild_sqt_objects(&parents, &buggy_f24);
        let buggy_ua = (buggy_objs[IDX_L_FOREARM].translation_vec3() - buggy_objs[IDX_L_UPPER_ARM].translation_vec3()).normalize();
        assert!(
            buggy_ua.x > 0.55,
            "without T-pose retargeting, Arthur's A-pose arm stabs horizontally into chest (+X), got {buggy_ua:?}"
        );

        let mut fixed_f24 = make_live_locals(&bones);
        let fixed_f24_layer = [ResolvedPoseLayer {
            layer_id: 12,
            priority: 10,
            mode: PoseLayerMode::Override,
            retarget: PoseRetargetMode::CanonicalDelta,
            pass: CrSkeletonPassOrder::PostAnimPreSkinning,
            weight: 1.0,
            canon_to_rest_obj_rot: q_align.to_array(),
            writes: vec![
                mk_retarget_write(IDX_L_UPPER_ARM, q_f24_u, true),
                mk_retarget_write(IDX_L_FOREARM, q_f24_f, true),
            ],
        }];
        apply_resolved_pose_layers_to_transform_v(
            &fixed_f24_layer,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            1.0,
            false,
            &mut fixed_f24,
        );
        let fixed_f24_objs = rebuild_sqt_objects(&parents, &fixed_f24);
        let f24_ua = (fixed_f24_objs[IDX_L_FOREARM].translation_vec3() - fixed_f24_objs[IDX_L_UPPER_ARM].translation_vec3()).normalize();
        let f24_fa = (fixed_f24_objs[IDX_L_HAND].translation_vec3() - fixed_f24_objs[IDX_L_FOREARM].translation_vec3()).normalize();
        assert!(deg_err(f24_ua, Vec3::NEG_Z) < 1.0, "Floss f24 L_UpperArm must hang straight down, got {f24_ua:?}");
        assert!(deg_err(f24_fa, Vec3::NEG_Z) < 1.0, "Floss f24 L_Forearm must hang straight down, got {f24_fa:?}");

        // - `f0`: L_UpperArm downward + inward cross (70 deg down + 25 deg forward swing in canonical space)
        //   plus 15 deg forward forearm swing — must match exact Blender canonical direction mapped via R_z(pi)
        //   into live `+Y`-forward entity space!
        let q_f0_u = (Quat::from_rotation_z(-25.0_f32.to_radians())
            * Quat::from_rotation_y(70.0_f32.to_radians()))
        .normalize();
        let q_f0_f = Quat::from_rotation_z(-15.0_f32.to_radians());
        let rz_pi = Quat::from_rotation_z(core::f32::consts::PI);
        let expected_f0_ua = rz_pi.mul_vec3(q_f0_u.mul_vec3(Vec3::X)).normalize();
        let expected_f0_fa = rz_pi.mul_vec3((q_f0_u * q_f0_f).mul_vec3(Vec3::X)).normalize();

        let mut fixed_f0 = make_live_locals(&bones);
        let fixed_f0_layer = [ResolvedPoseLayer {
            layer_id: 13,
            priority: 10,
            mode: PoseLayerMode::Override,
            retarget: PoseRetargetMode::CanonicalDelta,
            pass: CrSkeletonPassOrder::PostAnimPreSkinning,
            weight: 1.0,
            canon_to_rest_obj_rot: q_align.to_array(),
            writes: vec![
                mk_retarget_write(IDX_L_UPPER_ARM, q_f0_u, true),
                mk_retarget_write(IDX_L_FOREARM, q_f0_f, true),
            ],
        }];
        apply_resolved_pose_layers_to_transform_v(
            &fixed_f0_layer,
            CrSkeletonPassOrder::PostAnimPreSkinning,
            1.0,
            false,
            &mut fixed_f0,
        );
        let fixed_f0_objs = rebuild_sqt_objects(&parents, &fixed_f0);
        let f0_ua = (fixed_f0_objs[IDX_L_FOREARM].translation_vec3() - fixed_f0_objs[IDX_L_UPPER_ARM].translation_vec3()).normalize();
        let f0_fa = (fixed_f0_objs[IDX_L_HAND].translation_vec3() - fixed_f0_objs[IDX_L_FOREARM].translation_vec3()).normalize();
        assert!(
            deg_err(f0_ua, expected_f0_ua) < 1.0,
            "Floss f0 L_UpperArm mismatch: got {f0_ua:?}, expected {expected_f0_ua:?}"
        );
        assert!(
            deg_err(f0_fa, expected_f0_fa) < 1.0,
            "Floss f0 L_Forearm mismatch: got {f0_fa:?}, expected {expected_f0_fa:?}"
        );
        assert!(
            fixed_f0_objs[IDX_L_HAND].translation_vec3().y > 0.05,
            "Floss f0 hand must swing forward of torso (+Y in live entity space), got {:?}",
            fixed_f0_objs[IDX_L_HAND].translation_vec3()
        );

        // (c) Stage 1 `pre_expr_additive_applied_tick` prevents 2x additive double-application
        // even after Stage 2 clears `pre_expr_gen`, AND full-body `Override` `SKEL_ROOT`
        // translation is 100% idempotent across repeated Stage 1 + Stage 2 passes!
        let layout = CrFrameLayoutSpec::rdr2_rage8();
        let queue = CrSkeletonWriteQueue::new();
        let skel_ptr = 0x0000_0200_A270_0000usize;
        let frame_size = 0x60usize;
        let sentinel_off = frame_size - 0x20;
        let mut pose_entries = vec![0u8; 4 * layout.pose_entry_stride];
        for b in 0..4 {
            let base = b * layout.pose_entry_stride;
            for f in (0..12).step_by(2) {
                write_u16_le(&mut pose_entries, base + f, sentinel_off as u16);
            }
        }
        // Bone 0 (`SKEL_ROOT`): trans_read=0x00, trans_write=0x00.
        write_u16_le(&mut pose_entries, 0x00, 0x00);
        write_u16_le(&mut pose_entries, 0x06, 0x00);

        // c.1) True Stage-1 `Additive` layer: never double-applies after Stage 2 resets `pre_expr_gen`!
        let root_delta = [0.144_f32, 0.0, -0.047];
        assert!(queue.publish_tick(100, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(64514, 1),
                cr_skeleton_ptr: skel_ptr,
                expected_bone_count: 4,
                skel_scale: 1.0,
                owns_full_body_root: true,
                resolved_layers: vec![ResolvedPoseLayer {
                    layer_id: 99,
                    priority: 5,
                    mode: PoseLayerMode::Additive,
                    retarget: PoseRetargetMode::CanonicalDelta,
                    pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                    weight: 1.0,
                    canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
                    writes: vec![ResolvedBoneWrite {
                        bone_index: 0,
                        engine_bone_id: 0,
                        local_rotation: None,
                        local_translation: Some(root_delta),
                        local_scale: None,
                        rest_local_rot: [0.0, 0.0, 1.0, 0.0],
                        rest_local_pos: [0.0, 0.0, 0.0],
                        parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                        weight: 1.0,
                        apply_translation: true,
                    }],
                }],
                ..Default::default()
            });
        }));
        let mut add_buf = vec![0u8; frame_size];
        add_buf[sentinel_off..sentinel_off + 0x10].fill(0xFF);
        write_vec4_le(&mut add_buf, 0x00, [0.0, 0.0, 0.0, 0.0]);

        let (m_a1, r_a1) = queue.try_apply_pre_expression_cr_frame(
            skel_ptr,
            4,
            &layout,
            &mut add_buf,
            Some(&pose_entries),
            None,
            0,
        );
        assert!(m_a1 && r_a1.dofs_written == 1 && r_a1.all_pre_skin_covered);
        let pos_a1 = Vec3::from_slice(&read_vec4_le(&add_buf, 0x00)[..3]);
        assert!((pos_a1 - Vec3::new(-0.144, 0.0, -0.047)).length() < 1e-5);

        // Stage 2 runs and clears `pre_expr_gen`, keeping `pre_expr_additive_applied_tick` intact.
        let mut locals4 = [RageTransformV::IDENTITY; 4];
        locals4[0].translation = read_vec4_le(&add_buf, 0x00);
        let st2_a1 = queue.try_apply_stage2_for_transform_v_skeleton(skel_ptr, 4, true, &mut locals4);
        assert!(st2_a1.matched && st2_a1.pre_expr_ran && st2_a1.pre_skin_written == 0);

        // Second Stage 1 call on the SAME tick 100 and persistent `add_buf` must NOT add 2x!
        let (m_a2, r_a2) = queue.try_apply_pre_expression_cr_frame(
            skel_ptr,
            4,
            &layout,
            &mut add_buf,
            Some(&pose_entries),
            None,
            0,
        );
        assert!(m_a2 && r_a2.dofs_written == 0);
        let pos_a2 = Vec3::from_slice(&read_vec4_le(&add_buf, 0x00)[..3]);
        assert!(
            (pos_a2 - Vec3::new(-0.144, 0.0, -0.047)).length() < 1e-5,
            "additive SKEL_ROOT translation must stay 1.0x (-0.144, 0, -0.047), got {pos_a2:?}"
        );
        // Following Stage 2 must ALSO see preserved all_covered and not double-apply!
        locals4[0].translation = read_vec4_le(&add_buf, 0x00);
        let st2_a2 = queue.try_apply_stage2_for_transform_v_skeleton(skel_ptr, 4, true, &mut locals4);
        assert!(st2_a2.matched && st2_a2.pre_skin_written == 0);
        assert!((locals4[0].translation_vec3() - Vec3::new(-0.144, 0.0, -0.047)).length() < 1e-5);

        // c.2) Full-body `Override` `SKEL_ROOT` translation: eliminates vanilla idle offset and
        // stays exact 1.0x across repeated Stage 1 + Stage 2 cycles!
        assert!(queue.publish_tick(200, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(64514, 1),
                cr_skeleton_ptr: skel_ptr,
                expected_bone_count: 4,
                skel_scale: 1.0,
                owns_full_body_root: true,
                resolved_layers: vec![ResolvedPoseLayer {
                    layer_id: 100,
                    priority: 5,
                    mode: PoseLayerMode::Override,
                    retarget: PoseRetargetMode::CanonicalDelta,
                    pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                    weight: 1.0,
                    canon_to_rest_obj_rot: DEFAULT_CANON_TO_REST_OBJ_ROT,
                    writes: vec![ResolvedBoneWrite {
                        bone_index: 0,
                        engine_bone_id: 0,
                        local_rotation: None,
                        local_translation: Some(root_delta),
                        local_scale: None,
                        rest_local_rot: [0.0, 0.0, 1.0, 0.0],
                        rest_local_pos: [0.0, 0.0, 0.0],
                        parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                        weight: 1.0,
                        apply_translation: true,
                    }],
                }],
                ..Default::default()
            });
        }));
        let mut ov_buf = vec![0u8; frame_size];
        ov_buf[sentinel_off..sentinel_off + 0x10].fill(0xFF);
        // Seed vanilla idle hip sway offset before Stage 1 runs.
        write_vec4_le(&mut ov_buf, 0x00, [0.035, -0.020, 0.012, 0.0]);
        for pass_i in 0..3 {
            let (m_ov, r_ov) = queue.try_apply_pre_expression_cr_frame(
                skel_ptr,
                4,
                &layout,
                &mut ov_buf,
                Some(&pose_entries),
                None,
                0,
            );
            assert!(m_ov && r_ov.dofs_written == 1, "pass {pass_i}: override must write cleanly");
            let pos_ov = Vec3::from_slice(&read_vec4_le(&ov_buf, 0x00)[..3]);
            assert!(
                (pos_ov - Vec3::new(-0.144, 0.0, -0.047)).length() < 1e-5,
                "pass {pass_i}: override SKEL_ROOT must be exact 1.0x idempotent, got {pos_ov:?}"
            );
            let mut ov_locals = [RageTransformV::IDENTITY; 4];
            ov_locals[0].translation = read_vec4_le(&ov_buf, 0x00);
            let st2_ov = queue.try_apply_stage2_for_transform_v_skeleton(skel_ptr, 4, true, &mut ov_locals);
            assert!(st2_ov.matched && st2_ov.pre_expr_ran && st2_ov.pre_skin_written == 0);
        }
    }

    #[test]
    fn tpose_retarget_uses_explicit_world_level_flag_and_proportional_min_bone_len() {
        // Small rig with 0.035m limb segment (< legacy hardcoded 0.05m!), tilted 30 deg from +X,
        // and a terminal end-effector explicitly flagged `child_is_world_level: true` despite
        // a horizontal `+X` parent direction (proving no `canon_dir.z < -0.9` heuristic remains!).
        let q_tilt = Quat::from_rotation_y(30.0_f32.to_radians());
        let mk = |idx: u16, parent: i16, name: &str, rot: Quat, pos: [f32; 3]| LiveRestBone {
            bone_index: idx,
            engine_bone_id: 2000 + idx,
            parent_index: parent,
            name: name.to_string(),
            default_rot: rot.to_array(),
            default_pos: pos,
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: rot.to_array(),
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };
        let mut bones = vec![
            mk(0, -1, "SKEL_ROOT", Quat::IDENTITY, [0.0, 0.0, 0.0]),
            mk(1, 0, "LIMB_SEG", q_tilt, [0.0, 0.0, 0.10]),
            // End-effector counter-rotated so its rest object rot is IDENTITY (world-level).
            mk(2, 1, "END_EFFECTOR", q_tilt.conjugate(), [0.035, 0.0, 0.0]),
        ];
        let sub_spans = [(0usize, bones.len(), None)];
        compute_live_rest_object_rotations(&mut bones, &sub_spans);
        assert!(
            Quat::from_array(bones[2].rest_obj_rot).angle_between(Quat::IDENTITY) < 1e-4,
            "end-effector starts world-level"
        );

        let targets = [ResolvedRetargetLimbTarget {
            bone_index: 1,
            child_index: 2,
            canonical_dir: [1.0, 0.0, 0.0],
            child_is_world_level: true,
        }];
        // Proportional min_bone_len_m = 0.006m (small rig): 0.035m bone MUST be straightened!
        compute_live_tpose_retarget_frames(&mut bones, &sub_spans, Quat::IDENTITY, &targets, 0.006);

        let seg_retarget = Quat::from_array(bones[1].retarget_rest_local_rot);
        assert!(
            seg_retarget.angle_between(Quat::IDENTITY) < 1e-4,
            "0.035m tilted segment must straighten under proportional min_bone_len_m=0.006, got {seg_retarget:?}"
        );
        // End-effector virtual object orientation must remain world-level (IDENTITY), NOT tilted!
        let end_parent_virt = Quat::from_array(bones[2].retarget_parent_rest_obj_rot);
        let end_local_virt = Quat::from_array(bones[2].retarget_rest_local_rot);
        let end_obj_virt = (end_parent_virt * end_local_virt).normalize();
        assert!(
            end_obj_virt.angle_between(Quat::IDENTITY) < 1e-4,
            "child_is_world_level=true must keep end-effector world-level regardless of canonical_dir.z"
        );
    }

    #[test]
    fn live_six_dof_effector_places_offset_socket_and_matches_canonical_orientation() {
        // 3-bone right arm chain in entity object space:
        //   0: shoulder_parent (clavicle) at [0.18, 0.0, 1.38]
        //   1: upper_arm at [0.18, 0.0, 1.38], length 0.30 m
        //   2: forearm   at [0.44, 0.05, 1.24], length 0.26 m
        //   3: hand      at [0.58, 0.22, 1.12]
        let mut locals = [RageTransformV::IDENTITY; 4];
        locals[0].translation = [0.18, 0.0, 1.38, 0.0];
        locals[1].translation = [0.0, 0.0, 0.0, 0.0];
        locals[2].translation = [0.26, 0.05, -0.14, 0.0];
        locals[3].translation = [0.14, 0.17, -0.12, 0.0];

        let rebuild_objects = |locs: &[RageTransformV; 4]| -> [RageTransformV; 4] {
            let mut objs = [RageTransformV::IDENTITY; 4];
            objs[0] = locs[0];
            for i in 1..4 {
                let p_rot = objs[i - 1].rotation_quat();
                let p_pos = objs[i - 1].translation_vec3();
                let o_rot = (p_rot * locs[i].rotation_quat()).normalize();
                let o_pos = p_pos + p_rot.mul_vec3(locs[i].translation_vec3());
                objs[i].rotation = [o_rot.x, o_rot.y, o_rot.z, o_rot.w];
                objs[i].translation = [o_pos.x, o_pos.y, o_pos.z, 0.0];
            }
            objs
        };

        let objects_before = rebuild_objects(&locals);
        // Entity rotated 35 deg around Z in world space.
        let ent_q = Quat::from_rotation_z(35.0_f32.to_radians());
        let ent_pos = Vec3::new(10.0, -4.0, 2.0);
        let r_col = ent_q.mul_vec3(Vec3::X);
        let f_col = ent_q.mul_vec3(Vec3::Y);
        let u_col = ent_q.mul_vec3(Vec3::Z);
        let pm = RageMat34V {
            right: [r_col.x, r_col.y, r_col.z, 0.0],
            forward: [f_col.x, f_col.y, f_col.z, 0.0],
            up: [u_col.x, u_col.y, u_col.z, 0.0],
            pos: [ent_pos.x, ent_pos.y, ent_pos.z, 1.0],
        };
        let end_live_rest = Quat::from_rotation_y(40.0_f32.to_radians()).to_array();
        let target_rot_canon = Quat::from_euler(glam::EulerRot::XYZ, 0.25, -0.30, 0.80).normalize();
        // Bottle tip 14 cm out of SKEL_R_Hand (-X canonical) aimed at a reachable world point in front.
        let src_off = [-0.14_f32, 0.0, 0.0];
        let target_tip_world = ent_pos + ent_q.mul_vec3(Vec3::new(0.16, 0.44, 1.26));

        let eff = LiveSixDofEffector {
            upper_parent_idx: 0,
            upper_idx: 1,
            mid_idx: 2,
            end_idx: 3,
            source_offset_local: src_off,
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: target_tip_world.to_array(),
            target_rot_canon_world: Some(target_rot_canon.to_array()),
            end_live_rest_obj_rot: end_live_rest,
            position_weight: 1.0,
            orientation_weight: 1.0,
            is_leg: false,
            ..LiveSixDofEffector::default()
        };
        let solved = apply_live_six_dof_effectors(
            &mut locals,
            &objects_before,
            &pm,
            &[None, Some(eff), None, None],
        );
        assert_eq!(solved, 1);

        let objects_after = rebuild_objects(&locals);
        let hand_world_pos = ent_pos + ent_q.mul_vec3(objects_after[3].translation_vec3());
        let canon_root_q = (ent_q * Quat::from_rotation_z(core::f32::consts::PI)).normalize();
        let hand_world_rot_canon = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            objects_after[3].rotation_quat(),
            end_live_rest,
            canon_root_q,
        );
        let tip_world_after = hand_world_pos + hand_world_rot_canon.mul_vec3(Vec3::from_array(src_off));
        let pos_err_mm = (tip_world_after - target_tip_world).length() * 1000.0;
        let ori_err_deg = hand_world_rot_canon.angle_between(target_rot_canon).to_degrees();
        assert!(
            pos_err_mm < 2.0,
            "6-DoF effector must place offset bottle tip within 2 mm, got {pos_err_mm:.3} mm"
        );
        assert!(
            ori_err_deg < 0.5,
            "6-DoF effector must match canonical hand orientation within 0.5 deg, got {ori_err_deg:.3} deg"
        );
    }

    /// Solves one arm (clavicle, upper arm, forearm, hand at composite indices 0..=3, entity at
    /// the world origin) and returns `(elbow, wrist, forearm-to-hand-axis angle in degrees,
    /// hand orientation error in degrees)`.
    fn solve_wrist_relief_arm(
        shoulder: Vec3,
        elbow: Vec3,
        wrist: Vec3,
        wrist_target: Vec3,
        hand_target_canon: Quat,
        distal_axis_local: [f32; 3],
        measure_axis_local: Vec3,
    ) -> (Vec3, Vec3, f32, f32) {
        let mut locals = [RageTransformV::IDENTITY; 4];
        locals[0].translation = [shoulder.x, shoulder.y, shoulder.z, 0.0];
        let fore = elbow - shoulder;
        let hand = wrist - elbow;
        locals[2].translation = [fore.x, fore.y, fore.z, 0.0];
        locals[3].translation = [hand.x, hand.y, hand.z, 0.0];
        let rebuild = |locs: &[RageTransformV; 4]| -> [RageTransformV; 4] {
            let mut objs = [RageTransformV::IDENTITY; 4];
            objs[0] = locs[0];
            for i in 1..4 {
                let p_rot = objs[i - 1].rotation_quat();
                let p_pos = objs[i - 1].translation_vec3();
                let o_rot = (p_rot * locs[i].rotation_quat()).normalize();
                let o_pos = p_pos + p_rot.mul_vec3(locs[i].translation_vec3());
                objs[i].rotation = [o_rot.x, o_rot.y, o_rot.z, o_rot.w];
                objs[i].translation = [o_pos.x, o_pos.y, o_pos.z, 0.0];
            }
            objs
        };
        let before = rebuild(&locals);
        let rest = DEFAULT_CANON_TO_REST_OBJ_ROT;
        let eff = LiveSixDofEffector {
            upper_parent_idx: 0,
            upper_idx: 1,
            mid_idx: 2,
            end_idx: 3,
            target_world: wrist_target.to_array(),
            target_rot_canon_world: Some(hand_target_canon.to_array()),
            end_live_rest_obj_rot: rest,
            position_weight: 1.0,
            orientation_weight: 1.0,
            end_distal_axis_local: distal_axis_local,
            ..LiveSixDofEffector::default()
        };
        assert_eq!(
            apply_live_six_dof_effectors(
                &mut locals,
                &before,
                &RageMat34V::IDENTITY,
                &[None, Some(eff), None, None],
            ),
            1
        );
        let after = rebuild(&locals);
        let canon_root_q = Quat::from_rotation_z(core::f32::consts::PI);
        let hand_canon = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            after[3].rotation_quat(),
            rest,
            canon_root_q,
        );
        let elbow_after = after[2].translation_vec3();
        let wrist_after = after[3].translation_vec3();
        let forearm_dir = (wrist_after - elbow_after).normalize();
        let swing_deg = forearm_dir
            .angle_between(hand_canon.mul_vec3(measure_axis_local))
            .to_degrees();
        let ori_err_deg = hand_canon.angle_between(hand_target_canon).to_degrees();
        (elbow_after, wrist_after, swing_deg, ori_err_deg)
    }

    #[test]
    fn live_six_dof_effector_swivels_the_elbow_to_relieve_a_badly_bent_wrist() {
        // Right arm holding a prop up to a partner's mouth: the clip leaves the elbow low, the
        // corridor solve lifts the wrist 18 cm, and the hand must keep pointing across the body.
        let shoulder = Vec3::new(-0.1985, 1.2148, 1.4418);
        let elbow = Vec3::new(-0.3060, 1.1298, 1.1402);
        let wrist = Vec3::new(-0.0625, 0.9262, 1.1797);
        let wrist_target = Vec3::new(-0.0522, 0.8820, 1.3548);
        let distal_dir = Vec3::new(0.915, -0.329, -0.233).normalize();
        let hand_target = Quat::from_rotation_arc(Vec3::NEG_X, distal_dir);

        let (elbow_plain, wrist_plain, swing_plain, ori_plain) = solve_wrist_relief_arm(
            shoulder, elbow, wrist, wrist_target, hand_target, [0.0; 3], Vec3::NEG_X,
        );
        let (elbow_relief, wrist_relief, swing_relief, ori_relief) = solve_wrist_relief_arm(
            shoulder, elbow, wrist, wrist_target, hand_target, [-1.0, 0.0, 0.0], Vec3::NEG_X,
        );
        // Without relief the wrist is bent far past comfort; with it, the elbow lifts and the
        // wrist comes back to the comfort angle while the hand still lands exactly.
        assert!(swing_plain > 45.0, "baseline wrist swing {swing_plain:.1} deg");
        assert!(
            swing_relief <= SIX_DOF_WRIST_RELIEF_COMFORT_SWING_DEG + 1.0,
            "relieved wrist swing {swing_relief:.1} deg"
        );
        assert!(
            elbow_relief.z - elbow_plain.z > 0.08,
            "elbow should lift: plain z={:.3} relieved z={:.3}",
            elbow_plain.z,
            elbow_relief.z
        );
        for (label, w, ori) in [("plain", wrist_plain, ori_plain), ("relief", wrist_relief, ori_relief)] {
            assert!(
                (w - wrist_target).length() < 0.002,
                "{label}: wrist {:.2} mm off target",
                (w - wrist_target).length() * 1000.0
            );
            assert!(ori < 0.5, "{label}: hand orientation {ori:.2} deg off target");
        }
        // Bone lengths are untouched.
        assert!(((elbow_relief - shoulder).length() - (elbow - shoulder).length()).abs() < 1e-4);
        assert!(((wrist_relief - elbow_relief).length() - (wrist - elbow).length()).abs() < 1e-4);

        // A wrist that is already comfortable keeps the animated elbow exactly.
        let comfy_dir = (wrist_plain - elbow_plain).normalize();
        let comfy_target = Quat::from_rotation_arc(Vec3::NEG_X, comfy_dir);
        let (elbow_a, _, swing_a, _) = solve_wrist_relief_arm(
            shoulder, elbow, wrist, wrist_target, comfy_target, [0.0; 3], Vec3::NEG_X,
        );
        let (elbow_b, _, swing_b, _) = solve_wrist_relief_arm(
            shoulder, elbow, wrist, wrist_target, comfy_target, [-1.0, 0.0, 0.0], Vec3::NEG_X,
        );
        assert!(swing_a < 1.0 && swing_b < 1.0);
        assert!((elbow_a - elbow_b).length() < 1e-6);

        // The left arm mirrors the right.
        let mx = |v: Vec3| Vec3::new(-v.x, v.y, v.z);
        let (elbow_left, _, swing_left, _) = solve_wrist_relief_arm(
            mx(shoulder),
            mx(elbow),
            mx(wrist),
            mx(wrist_target),
            Quat::from_rotation_arc(Vec3::X, mx(distal_dir)),
            [1.0, 0.0, 0.0],
            Vec3::X,
        );
        assert!((elbow_left - mx(elbow_relief)).length() < 1e-3);
        assert!((swing_left - swing_relief).abs() < 0.1);
    }

    #[test]
    fn live_six_dof_wrist_relief_moves_the_elbow_continuously_as_the_target_moves() {
        let shoulder = Vec3::new(-0.1985, 1.2148, 1.4418);
        let elbow = Vec3::new(-0.3060, 1.1298, 1.1402);
        let wrist = Vec3::new(-0.0625, 0.9262, 1.1797);
        let distal_dir = Vec3::new(0.915, -0.329, -0.233).normalize();
        let hand_target = Quat::from_rotation_arc(Vec3::NEG_X, distal_dir);
        // Sweep the wrist target from the clip's own wrist up past the partner's mouth and the
        // hand axis through a quarter turn; the elbow must never jump.
        let mut prev: Option<Vec3> = None;
        let mut max_step = 0.0_f32;
        let mut relieved_any = false;
        for i in 0..=240 {
            let u = i as f32 / 240.0;
            let target = wrist + Vec3::new(0.02, -0.06, 0.26) * u;
            let hand = Quat::from_axis_angle(Vec3::Y, u * core::f32::consts::FRAC_PI_2) * hand_target;
            let (e_plain, _, _, _) = solve_wrist_relief_arm(
                shoulder, elbow, wrist, target, hand, [0.0; 3], Vec3::NEG_X,
            );
            let (e, w, _, _) = solve_wrist_relief_arm(
                shoulder, elbow, wrist, target, hand, [-1.0, 0.0, 0.0], Vec3::NEG_X,
            );
            assert!((w - target).length() < 0.002);
            relieved_any |= (e - e_plain).length() > 0.02;
            if let Some(p) = prev {
                max_step = max_step.max((e - p).length());
            }
            prev = Some(e);
        }
        assert!(relieved_any, "the sweep should pass through poses that need relief");
        assert!(max_step < 0.012, "elbow jumped {:.1} mm between steps", max_step * 1000.0);
    }

    #[test]
    fn bijection_write_fk_sample_six_dof_round_trip_matches_sub_millimeter_on_rdr2_a_pose_and_gta6_t_pose() {
        let rz_pi = Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT);
        let mk_bone = |idx: u16, parent: i16, name: &str, rot: Quat, pos: [f32; 3]| LiveRestBone {
            bone_index: idx,
            engine_bone_id: 1000 + idx,
            parent_index: parent,
            name: name.to_string(),
            default_rot: rot.normalize().to_array(),
            default_pos: pos,
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: rot.normalize().to_array(),
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };

        // 1) A-pose RDR2 rig (`SKEL_ROOT.default_rot = R_z(pi)`, `canon_to_rest = I`,
        //    39.3 deg shoulder droop + 28.5 deg forward elbow bend + rolled bone axes).
        let q_axis_roll = Quat::from_euler(glam::EulerRot::XYZ, 0.35, -0.55, 1.15);
        let q_droop_39_3 = Quat::from_rotation_y(-39.3_f32.to_radians()); // droops -X down toward -Z
        let q_elbow_28_5 = Quat::from_rotation_z(-28.5_f32.to_radians()); // bends -X forward toward -Y
        let rdr2_upper_obj = (q_droop_39_3 * q_axis_roll).normalize();
        let rdr2_forearm_obj = (q_elbow_28_5 * rdr2_upper_obj).normalize();
        let rdr2_hand_obj = (rdr2_forearm_obj * Quat::from_rotation_x(0.45)).normalize();
        let rdr2_upper_dir_local = q_axis_roll.conjugate().mul_vec3(Vec3::NEG_X) * 0.30;
        let rdr2_forearm_dir_local = q_axis_roll.conjugate().mul_vec3(Vec3::NEG_X) * 0.26;
        let rdr2_bones = vec![
            mk_bone(0, -1, "SKEL_ROOT", rz_pi, [0.0, 0.0, 0.0]),
            mk_bone(1, 0, "SKEL_Spine3", rz_pi.conjugate(), [0.0, 0.0, 1.38]),
            mk_bone(2, 1, "SKEL_R_Clavicle", Quat::IDENTITY, [-0.05, 0.0, 0.04]),
            mk_bone(3, 2, "SKEL_R_UpperArm", rdr2_upper_obj, [-0.14, 0.0, 0.0]),
            mk_bone(
                4,
                3,
                "SKEL_R_Forearm",
                (rdr2_upper_obj.conjugate() * rdr2_forearm_obj).normalize(),
                rdr2_upper_dir_local.to_array(),
            ),
            mk_bone(
                5,
                4,
                "SKEL_R_Hand",
                (rdr2_forearm_obj.conjugate() * rdr2_hand_obj).normalize(),
                rdr2_forearm_dir_local.to_array(),
            ),
        ];

        // 2) T-pose GTA VI-style rig (`SKEL_ROOT.default_rot = I`, `canon_to_rest = R_z(pi)`,
        //    horizontal +X arms in +Y-forward rest object space with non-identity rolled axes).
        let gta6_roll = Quat::from_euler(glam::EulerRot::XYZ, -0.4, 0.8, -0.6);
        let gta6_dir_local = gta6_roll.conjugate().mul_vec3(Vec3::X);
        let gta6_bones = vec![
            mk_bone(0, -1, "SKEL_ROOT", Quat::IDENTITY, [0.0, 0.0, 0.0]),
            mk_bone(1, 0, "SKEL_Spine3", Quat::IDENTITY, [0.0, 0.0, 1.38]),
            mk_bone(2, 1, "SKEL_R_Clavicle", Quat::IDENTITY, [0.05, 0.0, 0.04]),
            mk_bone(3, 2, "SKEL_R_UpperArm", gta6_roll, [0.14, 0.0, 0.0]),
            mk_bone(4, 3, "SKEL_R_Forearm", Quat::IDENTITY, (gta6_dir_local * 0.30).to_array()),
            mk_bone(
                5,
                4,
                "SKEL_R_Hand",
                Quat::from_rotation_y(-0.35),
                (gta6_dir_local * 0.26).to_array(),
            ),
        ];

        let rigs = [
            ("rdr2_a_pose", rdr2_bones, Quat::IDENTITY, true),
            ("gta6_t_pose", gta6_bones, rz_pi, false),
        ];

        let ent_q = Quat::from_rotation_z(42.0_f32.to_radians());
        let ent_pos = Vec3::new(-415.2, 230.8, 72.4);
        let r_col = ent_q.mul_vec3(Vec3::X);
        let f_col = ent_q.mul_vec3(Vec3::Y);
        let u_col = ent_q.mul_vec3(Vec3::Z);
        let pm = RageMat34V {
            right: [r_col.x, r_col.y, r_col.z, 0.0],
            forward: [f_col.x, f_col.y, f_col.z, 0.0],
            up: [u_col.x, u_col.y, u_col.z, 0.0],
            pos: [ent_pos.x, ent_pos.y, ent_pos.z, 1.0],
        };
        let canon_root_q = (ent_q * rz_pi).normalize();

        let q_upper_canon = Quat::from_euler(glam::EulerRot::XYZ, 0.35, -0.45, -0.75).normalize();
        let q_forearm_canon = Quat::from_euler(glam::EulerRot::XYZ, 0.10, 0.20, -0.55).normalize();
        let q_hand_canon = Quat::from_euler(glam::EulerRot::XYZ, -0.22, 0.30, 0.18).normalize();
        let expected_hand_canon_world =
            (canon_root_q * q_upper_canon * q_forearm_canon * q_hand_canon).normalize();

        for (label, mut bones, canon_to_rest_q, expect_a_pose_divergence) in rigs {
            let sub_spans = [(0usize, bones.len(), None)];
            compute_live_rest_object_rotations(&mut bones, &sub_spans);
            let targets = [
                ResolvedRetargetLimbTarget {
                    bone_index: 3,
                    child_index: 4,
                    canonical_dir: [-1.0, 0.0, 0.0],
                    child_is_world_level: false,
                },
                ResolvedRetargetLimbTarget {
                    bone_index: 4,
                    child_index: 5,
                    canonical_dir: [-1.0, 0.0, 0.0],
                    child_is_world_level: false,
                },
            ];
            compute_live_tpose_retarget_frames(&mut bones, &sub_spans, canon_to_rest_q, &targets, 0.01);

            let raw_vs_retarget_deg = Quat::from_array(bones[5].rest_obj_rot)
                .angle_between(Quat::from_array(bones[5].retarget_obj_rot))
                .to_degrees();
            if expect_a_pose_divergence {
                assert!(
                    raw_vs_retarget_deg > 35.0,
                    "{label}: A-pose must have >35 deg raw vs virtual T-pose hand difference, got {raw_vs_retarget_deg:.2} deg"
                );
            } else {
                assert!(
                    raw_vs_retarget_deg < 0.1,
                    "{label}: T-pose retarget_obj_rot should match rest_obj_rot, got {raw_vs_retarget_deg:.4} deg"
                );
            }

            let rest_root_to_live_root = (rz_pi * canon_to_rest_q.conjugate()).normalize();
            let end_live_retarget =
                (rest_root_to_live_root * Quat::from_array(bones[5].retarget_obj_rot)).normalize();

            // Start from live entity-space rest locals (`SKEL_ROOT` aligned into `+Y`-forward).
            let parents: Vec<i16> = bones.iter().map(|b| b.parent_index).collect();
            let mut locals: Vec<RageTransformV> = bones
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let rot = if i == 0 {
                        (rest_root_to_live_root * Quat::from_array(b.default_rot))
                            .normalize()
                            .to_array()
                    } else {
                        b.default_rot
                    };
                    RageTransformV {
                        rotation: rot,
                        translation: [b.default_pos[0], b.default_pos[1], b.default_pos[2], 0.0],
                        scale: [1.0, 1.0, 1.0, 1.0],
                    }
                })
                .collect();

            // 1) WRITE canonical pose via `ResolvedPoseLayer` (virtual T-pose frames).
            let mk_write = |idx: usize, q_canon: Quat| ResolvedBoneWrite {
                bone_index: idx as u16,
                engine_bone_id: bones[idx].engine_bone_id,
                local_rotation: Some(q_canon.to_array()),
                local_translation: None,
                local_scale: None,
                rest_local_rot: bones[idx].retarget_rest_local_rot,
                rest_local_pos: bones[idx].default_pos,
                parent_rest_obj_rot: bones[idx].retarget_parent_rest_obj_rot,
                weight: 1.0,
                apply_translation: false,
            };
            let layer = ResolvedPoseLayer {
                layer_id: 1,
                priority: 0,
                mode: PoseLayerMode::Override,
                retarget: PoseRetargetMode::CanonicalDelta,
                pass: CrSkeletonPassOrder::PostAnimPreSkinning,
                weight: 1.0,
                canon_to_rest_obj_rot: canon_to_rest_q.to_array(),
                writes: vec![
                    mk_write(3, q_upper_canon),
                    mk_write(4, q_forearm_canon),
                    mk_write(5, q_hand_canon),
                ],
            };
            let written = apply_resolved_pose_layers_to_transform_v(
                &[layer],
                CrSkeletonPassOrder::PostAnimPreSkinning,
                1.0,
                false,
                &mut locals,
            );
            assert_eq!(written, 3);

            // 2) RAGE FK -> SAMPLE canonical world pose using `retarget_obj_rot`.
            let objects_written = rebuild_sqt_objects(&parents, &locals);
            let sampled_hand_world_pos =
                object_to_world_pos(&pm, objects_written[5].translation_vec3());
            let sampled_hand_canon_world =
                crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
                    objects_written[5].rotation_quat(),
                    end_live_retarget.to_array(),
                    canon_root_q,
                );
            let write_read_ori_err_deg = sampled_hand_canon_world
                .angle_between(expected_hand_canon_world)
                .to_degrees();
            assert!(
                write_read_ori_err_deg < 0.05,
                "{label}: Write->FK->Sample orientation mismatch {write_read_ori_err_deg:.4} deg"
            );

            // Verify a 19 cm bottle tip in canonical hand space.
            let bottle_tip_local = [-0.19_f32, 0.0, 0.0];
            let target_tip_world = sampled_hand_world_pos
                + sampled_hand_canon_world.mul_vec3(Vec3::from_array(bottle_tip_local));

            // 3) Perturb arm away from written pose, then run 6-DoF solve -> FK and verify exact recovery!
            let mut locals_perturbed = locals.clone();
            let q_perturb = Quat::from_euler(glam::EulerRot::XYZ, 0.25, -0.18, 0.30).normalize();
            locals_perturbed[3].rotation = (q_perturb * locals[3].rotation_quat()).normalize().to_array();
            locals_perturbed[4].rotation = (Quat::from_rotation_z(0.22) * locals[4].rotation_quat())
                .normalize()
                .to_array();
            locals_perturbed[5].rotation = (Quat::from_rotation_x(-0.40) * locals[5].rotation_quat())
                .normalize()
                .to_array();
            let objects_perturbed = rebuild_sqt_objects(&parents, &locals_perturbed);

            let eff = LiveSixDofEffector {
                upper_parent_idx: 2,
                upper_idx: 3,
                mid_idx: 4,
                end_idx: 5,
                source_offset_local: bottle_tip_local,
                source_rot_local: [0.0, 0.0, 0.0, 1.0],
                target_world: target_tip_world.to_array(),
                target_rot_canon_world: Some(sampled_hand_canon_world.to_array()),
                end_live_rest_obj_rot: end_live_retarget.to_array(),
                position_weight: 1.0,
                orientation_weight: 1.0,
                is_leg: false,
                ..LiveSixDofEffector::default()
            };
            let solved = apply_live_six_dof_effectors(
                &mut locals_perturbed,
                &objects_perturbed,
                &pm,
                &[Some(eff), None, None, None],
            );
            assert_eq!(solved, 1);

            let objects_solved = rebuild_sqt_objects(&parents, &locals_perturbed);
            let solved_hand_world_pos =
                object_to_world_pos(&pm, objects_solved[5].translation_vec3());
            let solved_hand_canon_world =
                crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
                    objects_solved[5].rotation_quat(),
                    end_live_retarget.to_array(),
                    canon_root_q,
                );
            let solved_tip_world = solved_hand_world_pos
                + solved_hand_canon_world.mul_vec3(Vec3::from_array(bottle_tip_local));

            let pos_err_mm = (solved_tip_world - target_tip_world).length() * 1000.0;
            let ori_err_deg = solved_hand_canon_world
                .angle_between(sampled_hand_canon_world)
                .to_degrees();
            assert!(
                pos_err_mm < 1.0,
                "{label}: round-trip 6-DoF tip error must be < 1.0 mm, got {pos_err_mm:.4} mm"
            );
            assert!(
                ori_err_deg < 0.5,
                "{label}: round-trip 6-DoF hand orientation error must be < 0.5 deg, got {ori_err_deg:.4} deg"
            );
        }
    }

    #[test]
    fn live_six_dof_effector_upstream_reach_sharing_and_ergonomic_clamps_stay_bounded() {
        // Hierarchy:
        //   0: root (-1)
        //   1: spine3 (0)      at [0.0, 0.0, 1.32]
        //   2: r_clavicle (1)  at [0.04, 0.0, 1.38]
        //   3: r_upper (2)     at [0.18, 0.0, 1.38]  (L1 = 0.28 m)
        //   4: r_forearm (3)   at [0.43, 0.08, 1.28] (L2 = 0.25 m)
        //   5: r_hand (4)      at [0.58, 0.26, 1.19]
        let parents: [i16; 6] = [-1, 0, 1, 2, 3, 4];
        let mut base_locals = [RageTransformV::IDENTITY; 6];
        base_locals[1].translation = [0.0, 0.0, 1.32, 0.0];
        base_locals[2].translation = [0.04, 0.0, 0.06, 0.0];
        base_locals[3].translation = [0.14, 0.0, 0.0, 0.0];
        base_locals[4].translation = [0.25, 0.08, -0.10, 0.0];
        base_locals[5].translation = [0.15, 0.18, -0.09, 0.0];
        let base_objs = rebuild_sqt_objects(&parents, &base_locals);
        let pm = RageMat34V::IDENTITY;
        let rz_pi = Quat::from_array(DEFAULT_CANON_TO_REST_OBJ_ROT);

        // 1) Over-extended target 8 cm past L1+L2: upstream reach sharing via clavicle + spine3
        //    must reduce hand-to-target error while respecting clavicle <= 25 deg and spine3 <= 12 deg.
        let l1 = (base_objs[4].translation_vec3() - base_objs[3].translation_vec3()).length();
        let l2 = (base_objs[5].translation_vec3() - base_objs[4].translation_vec3()).length();
        let far_target = base_objs[3].translation_vec3() + Vec3::new(0.0, l1 + l2 + 0.08, 0.0);

        let mut locals_no_share = base_locals;
        let eff_no_share = LiveSixDofEffector {
            upper_parent_idx: 2,
            upper_idx: 3,
            mid_idx: 4,
            end_idx: 5,
            target_world: far_target.to_array(),
            end_live_rest_obj_rot: rz_pi.to_array(),
            position_weight: 1.0,
            orientation_weight: 0.0,
            ..LiveSixDofEffector::default()
        };
        assert_eq!(
            apply_live_six_dof_effectors(
                &mut locals_no_share,
                &base_objs,
                &pm,
                &[Some(eff_no_share), None, None, None],
            ),
            1
        );
        let err_no_share = (rebuild_sqt_objects(&parents, &locals_no_share)[5].translation_vec3()
            - far_target)
            .length();

        let mut locals_share = base_locals;
        let eff_share = LiveSixDofEffector {
            clavicle_idx: 2,
            spine3_idx: 1,
            spine_reach_share: 1.0,
            ..eff_no_share
        };
        assert_eq!(
            apply_live_six_dof_effectors(
                &mut locals_share,
                &base_objs,
                &pm,
                &[Some(eff_share), None, None, None],
            ),
            1
        );
        let err_share = (rebuild_sqt_objects(&parents, &locals_share)[5].translation_vec3()
            - far_target)
            .length();
        let clav_deg = locals_share[2]
            .rotation_quat()
            .angle_between(base_locals[2].rotation_quat())
            .to_degrees();
        let spine_deg = locals_share[1]
            .rotation_quat()
            .angle_between(base_locals[1].rotation_quat())
            .to_degrees();
        assert!(
            err_share + 0.03 < err_no_share,
            "upstream reach sharing must cut reach deficit by >3 cm (no_share={err_no_share:.4}m, share={err_share:.4}m)"
        );
        assert!(
            clav_deg > 1.0 && clav_deg <= SIX_DOF_MAX_CLAVICLE_SWING_DEG + 0.1,
            "clavicle swing {clav_deg:.2} deg out of bounds"
        );
        assert!(
            spine_deg <= SIX_DOF_MAX_SPINE_SWING_DEG + 0.1,
            "spine3 swing {spine_deg:.2} deg out of bounds"
        );

        // 2) Ergonomic wrist clamp: requesting a 160 deg wrist twist from neutral must be clamped
        //    to `max_wrist_deviation_deg = 85 deg`.
        let mut locals_clamp = base_locals;
        let impossible_target =
            (rz_pi * Quat::from_rotation_x(160.0_f32.to_radians())).normalize();
        let eff_wrist = LiveSixDofEffector {
            upper_parent_idx: 2,
            upper_idx: 3,
            mid_idx: 4,
            end_idx: 5,
            target_world: base_objs[5].translation_vec3().to_array(),
            target_rot_canon_world: Some(impossible_target.to_array()),
            end_live_rest_obj_rot: Quat::IDENTITY.to_array(),
            position_weight: 0.0,
            orientation_weight: 1.0,
            end_neutral_local_rot: [0.0, 0.0, 0.0, 1.0],
            max_wrist_deviation_deg: SIX_DOF_DEFAULT_MAX_WRIST_DEVIATION_DEG,
            ..LiveSixDofEffector::default()
        };
        assert_eq!(
            apply_live_six_dof_effectors(
                &mut locals_clamp,
                &base_objs,
                &pm,
                &[Some(eff_wrist), None, None, None],
            ),
            1
        );
        let wrist_dev_deg = locals_clamp[5]
            .rotation_quat()
            .angle_between(Quat::IDENTITY)
            .to_degrees();
        assert!(
            wrist_dev_deg <= SIX_DOF_DEFAULT_MAX_WRIST_DEVIATION_DEG + 0.5,
            "wrist deviation must clamp to <= 85 deg, got {wrist_dev_deg:.2} deg"
        );

        // 3) Ergonomic minimum elbow interior angle: collapsing target onto shoulder must stay
        //    above `min_elbow_interior_deg = 25 deg`.
        let mut locals_elbow = base_locals;
        let eff_elbow = LiveSixDofEffector {
            upper_parent_idx: 2,
            upper_idx: 3,
            mid_idx: 4,
            end_idx: 5,
            target_world: base_objs[3].translation_vec3().to_array(),
            end_live_rest_obj_rot: rz_pi.to_array(),
            position_weight: 1.0,
            orientation_weight: 0.0,
            min_elbow_interior_deg: SIX_DOF_DEFAULT_MIN_ELBOW_INTERIOR_DEG,
            ..LiveSixDofEffector::default()
        };
        assert_eq!(
            apply_live_six_dof_effectors(
                &mut locals_elbow,
                &base_objs,
                &pm,
                &[Some(eff_elbow), None, None, None],
            ),
            1
        );
        let objs_elbow = rebuild_sqt_objects(&parents, &locals_elbow);
        let u_to_e = (objs_elbow[3].translation_vec3() - objs_elbow[4].translation_vec3()).normalize();
        let h_to_e = (objs_elbow[5].translation_vec3() - objs_elbow[4].translation_vec3()).normalize();
        let interior_deg = u_to_e.dot(h_to_e).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            interior_deg >= SIX_DOF_DEFAULT_MIN_ELBOW_INTERIOR_DEG - 0.5,
            "elbow interior angle must stay >= 25 deg, got {interior_deg:.2} deg"
        );
    }

    #[test]
    fn wrist_clamp_lever_arm_resolve_keeps_prop_tip_on_target_and_pelvis_ik_propagates_hips() {
        // 1) Wrist clamp lever-arm 2-iter Gauss-Seidel re-solve:
        //    0.20 m bottle offset on hand + 30 deg max_wrist_deviation_deg with 75 deg requested tilt.
        let parents: [i16; 6] = [-1, 0, 1, 2, 3, 4];
        let mut locals = [RageTransformV::IDENTITY; 6];
        locals[1].translation = [0.0, 0.0, 1.32, 0.0];
        locals[2].translation = [0.04, 0.0, 0.06, 0.0];
        locals[3].translation = [0.14, 0.0, 0.0, 0.0];
        locals[4].translation = [0.26, 0.08, -0.06, 0.0];
        locals[5].translation = [0.15, 0.16, -0.04, 0.0];
        let objs = rebuild_sqt_objects(&parents, &locals);
        let pm = RageMat34V::IDENTITY;
        let rz_pi = Quat::from_rotation_z(core::f32::consts::PI);
        let bottle_off = [0.0, 0.20, 0.0];
        // Comfortably inside L1+L2 (= 0.50 m) from shoulder objs[3] = (0.18, 0.0, 1.38).
        let target_world = objs[3].translation_vec3() + Vec3::new(0.14, 0.24, -0.02);
        let target_rot = (rz_pi * Quat::from_rotation_x(75.0_f32.to_radians())).normalize();

        let eff = LiveSixDofEffector {
            upper_parent_idx: 2,
            upper_idx: 3,
            mid_idx: 4,
            end_idx: 5,
            source_offset_local: bottle_off,
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: target_world.to_array(),
            target_rot_canon_world: Some(target_rot.to_array()),
            end_live_rest_obj_rot: Quat::IDENTITY.to_array(),
            position_weight: 1.0,
            orientation_weight: 1.0,
            end_neutral_local_rot: [0.0, 0.0, 0.0, 1.0],
            max_wrist_deviation_deg: 30.0,
            ..LiveSixDofEffector::default()
        };
        assert_eq!(
            apply_live_six_dof_effectors(&mut locals, &objs, &pm, &[Some(eff), None, None, None]),
            1
        );
        let solved_objs = rebuild_sqt_objects(&parents, &locals);
        let hand_canon_world = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            solved_objs[5].rotation_quat(),
            Quat::IDENTITY.to_array(),
            rz_pi,
        );
        let tip_world = solved_objs[5].translation_vec3()
            + hand_canon_world.mul_vec3(Vec3::from_array(bottle_off));
        let tip_err_mm = (tip_world - target_world).length() * 1000.0;
        let reach_dist = (solved_objs[5].translation_vec3() - objs[3].translation_vec3()).length();
        let l1_dbg = (objs[4].translation_vec3() - objs[3].translation_vec3()).length();
        let l2_dbg = (objs[5].translation_vec3() - objs[4].translation_vec3()).length();
        let target_wrist_at_solved =
            target_world - hand_canon_world.mul_vec3(Vec3::from_array(bottle_off));
        let req_reach_dist = (target_wrist_at_solved - objs[3].translation_vec3()).length();
        assert!(
            tip_err_mm < 3.0,
            "2-iter lever-arm re-solve must keep 20cm bottle tip < 3 mm on target, got {tip_err_mm:.3} mm (reach={reach_dist:.4}, req_reach={req_reach_dist:.4}, l1+l2={:.4}, solved_hand={:?}, target_wrist={:?})",
            l1_dbg + l2_dbg,
            solved_objs[5].translation_vec3(),
            target_wrist_at_solved,
        );

        // 2) Pelvis drop + leg IK propagation: shifting pelvis -0.15 m downward must propagate
        //    into hip origins so foot lands accurately on the floor target.
        let leg_parents: [i16; 5] = [-1, 0, 1, 2, 3]; // 0=root, 1=pelvis, 2=thigh, 3=calf, 4=foot
        let mut leg_locals = [RageTransformV::IDENTITY; 5];
        leg_locals[1].translation = [0.0, 0.0, 0.92, 0.0];
        leg_locals[2].translation = [-0.10, 0.0, -0.04, 0.0];
        leg_locals[3].translation = [0.0, -0.02, -0.43, 0.0];
        leg_locals[4].translation = [0.0, 0.02, -0.43, 0.0];
        let leg_objs = rebuild_sqt_objects(&leg_parents, &leg_locals);
        let foot_pin_target = leg_objs[4].translation_vec3();
        let knee_pole = leg_objs[3].translation_vec3() + Vec3::new(0.0, -0.30, 0.0);
        let leg_pin = LiveTwoBoneIkPin {
            upper_parent_idx: 1,
            upper_idx: 2,
            mid_idx: 3,
            end_idx: 4,
            target_world: foot_pin_target.to_array(),
            pole_world: knee_pole.to_array(),
            weight: 1.0,
            keep_end_level: false,
        };
        let ops = apply_live_pelvis_offset_and_ik(
            &mut leg_locals,
            &leg_objs,
            &pm,
            1,
            0,
            Some(([0.0, 0.0, -0.15], 1.0)),
            &[Some(leg_pin), None, None, None],
        );
        assert_eq!(ops, 2);
        let solved_legs = rebuild_sqt_objects(&leg_parents, &leg_locals);
        let foot_err_mm = (solved_legs[4].translation_vec3() - foot_pin_target).length() * 1000.0;
        assert!(
            foot_err_mm < 5.0,
            "pelvis drop + propagated leg IK must plant foot within 5 mm of floor, got {foot_err_mm:.2} mm"
        );
    }

    #[test]
    fn forearm_pronation_roll_and_align_normal_socket_axis() {
        let parents: [i16; 6] = [-1, 0, 1, 2, 3, 4];
        let mut locals = [RageTransformV::IDENTITY; 6];
        locals[1].translation = [0.0, 0.0, 0.92, 0.0];
        locals[2].translation = [0.0, 0.0, 0.46, 0.0];
        locals[3].translation = [0.18, 0.0, 0.0, 0.0];
        // Pre-bend elbow (`upper = +45 deg Z`, `mid = -45 deg Z`) so forearm runs along +X
        // well inside `0.94 * (L1+L2)` (zero soft-stretch) and `roll_80` is pure axial pronation.
        locals[3].rotation = Quat::from_rotation_z(45.0_f32.to_radians()).to_array();
        locals[4].translation = [0.25, 0.0, 0.0, 0.0];
        locals[4].rotation = Quat::from_rotation_z(-45.0_f32.to_radians()).to_array();
        locals[5].translation = [0.25, 0.0, 0.0, 0.0]; // hand along +X
        let objs = rebuild_sqt_objects(&parents, &locals);
        let pm = RageMat34V::IDENTITY;
        let rz_pi = Quat::from_rotation_z(core::f32::consts::PI);

        // 1) Pure 80-deg axial pronation on hand: forearm must absorb ~80% (~64 deg) of the roll
        //    so wrist local deviation stays <= 20 deg while world hand pose remains exact.
        let comfortable_target = objs[5].translation_vec3();
        let roll_80 = Quat::from_rotation_x(80.0_f32.to_radians());
        let target_rot = (rz_pi * roll_80).normalize();
        let eff_roll = LiveSixDofEffector {
            upper_parent_idx: 2,
            upper_idx: 3,
            mid_idx: 4,
            end_idx: 5,
            source_offset_local: [0.0; 3],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: comfortable_target.to_array(),
            target_rot_canon_world: Some(target_rot.to_array()),
            end_live_rest_obj_rot: Quat::IDENTITY.to_array(),
            position_weight: 1.0,
            orientation_weight: 1.0,
            end_neutral_local_rot: [0.0, 0.0, 0.0, 1.0],
            max_wrist_deviation_deg: 85.0,
            align_mode: 2,
            ..LiveSixDofEffector::default()
        };
        let mut roll_locals = locals;
        assert_eq!(
            apply_live_six_dof_effectors(&mut roll_locals, &objs, &pm, &[Some(eff_roll), None, None, None]),
            1
        );
        let wrist_local_deg = Quat::IDENTITY
            .angle_between(roll_locals[5].rotation_quat())
            .to_degrees();
        let forearm_delta_deg = locals[4]
            .rotation_quat()
            .angle_between(roll_locals[4].rotation_quat())
            .to_degrees();
        let solved_roll_objs = rebuild_sqt_objects(&parents, &roll_locals);
        let hand_canon = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            solved_roll_objs[5].rotation_quat(),
            Quat::IDENTITY.to_array(),
            rz_pi,
        );
        let ori_err_deg = hand_canon.angle_between(target_rot).to_degrees();
        let pos_err_mm =
            (solved_roll_objs[5].translation_vec3() - comfortable_target).length() * 1000.0;
        assert!(
            (forearm_delta_deg - 48.0).abs() < 2.0 && (wrist_local_deg - 32.0).abs() < 2.0,
            "forearm should absorb 60% (~48 deg) and hand 40% (~32 deg) of 80-deg axial roll: forearm_delta={forearm_delta_deg:.1}deg wrist={wrist_local_deg:.1}deg"
        );
        assert!(
            ori_err_deg < 0.2 && pos_err_mm < 0.2,
            "forearm roll sharing must keep exact hand world pose: ori_err={ori_err_deg:.3}deg pos_err={pos_err_mm:.3}mm"
        );

        // 2) AlignNormal with rotated prop socket (`R_z(165 deg)` like `tonic_vial_tip`) must
        //    align the socket's actual `+Y` axis onto target `+Y` without forcing an upside-down roll.
        let src_rot = Quat::from_rotation_z(165.0_f32.to_radians());
        let target_socket_rot = (Quat::from_rotation_x(25.0_f32.to_radians())
            * Quat::from_rotation_y(110.0_f32.to_radians()))
        .normalize();
        let eff_align = LiveSixDofEffector {
            upper_parent_idx: 2,
            upper_idx: 3,
            mid_idx: 4,
            end_idx: 5,
            source_offset_local: [0.0; 3],
            source_rot_local: src_rot.to_array(),
            target_world: objs[5].translation_vec3().to_array(),
            target_rot_canon_world: Some(target_socket_rot.to_array()),
            end_live_rest_obj_rot: Quat::IDENTITY.to_array(),
            position_weight: 1.0,
            orientation_weight: 1.0,
            end_neutral_local_rot: [0.0, 0.0, 0.0, 1.0],
            max_wrist_deviation_deg: 85.0,
            align_mode: 1,
            ..LiveSixDofEffector::default()
        };
        let mut align_locals = locals;
        assert_eq!(
            apply_live_six_dof_effectors(&mut align_locals, &objs, &pm, &[Some(eff_align), None, None, None]),
            1
        );
        let solved_align_objs = rebuild_sqt_objects(&parents, &align_locals);
        let solved_hand_canon = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            solved_align_objs[5].rotation_quat(),
            Quat::IDENTITY.to_array(),
            rz_pi,
        );
        let solved_socket_axis = (solved_hand_canon * src_rot).mul_vec3(Vec3::Y).normalize();
        let expected_socket_axis = target_socket_rot.mul_vec3(Vec3::Y).normalize();
        let axis_err_deg = solved_socket_axis
            .dot(expected_socket_axis)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        assert!(
            axis_err_deg < 1.0,
            "AlignNormal must align rotated socket +Y coaxially (< 1 deg), got {axis_err_deg:.2} deg"
        );
    }

    #[test]
    fn forearm_roll_helper_untwists_elbow_and_splits_pronation() {
        // 7-bone rig matching RAGE hierarchy: 4 = SKEL_R_Forearm, 5 = SKEL_R_Hand,
        // 6 = RB_R_ForeArmRoll (sibling child of forearm, zero hand children).
        let parents: [i16; 7] = [-1, 0, 1, 2, 3, 4, 4];
        let mut locals = [RageTransformV::IDENTITY; 7];
        locals[1].translation = [0.0, 0.0, 0.92, 0.0];
        locals[2].translation = [0.0, 0.0, 0.46, 0.0];
        locals[3].translation = [0.18, 0.0, 0.0, 0.0];
        locals[3].rotation = Quat::from_rotation_z(45.0_f32.to_radians()).to_array();
        locals[4].translation = [0.25, 0.0, 0.0, 0.0];
        // Pre-twist forearm by -70 deg about +X (simulating a twisted base clip elbow).
        locals[4].rotation = (Quat::from_rotation_z(-45.0_f32.to_radians())
            * Quat::from_rotation_x(-70.0_f32.to_radians()))
        .normalize()
        .to_array();
        locals[5].translation = [0.25, 0.0, 0.0, 0.0];
        locals[6].translation = [0.125, 0.0, 0.0, 0.0];
        let objs = rebuild_sqt_objects(&parents, &locals);
        let pm = RageMat34V::IDENTITY;
        let rz_pi = Quat::from_rotation_z(core::f32::consts::PI);

        // Request 90 deg axial pronation + 30 deg wrist pitch (combined > 85 deg, but both
        // within independent physiological limits: twist <= 105 deg, swing <= 85 deg).
        let target_rot = (rz_pi
            * Quat::from_rotation_x(90.0_f32.to_radians())
            * Quat::from_rotation_y(30.0_f32.to_radians()))
        .normalize();
        let target_pos = objs[5].translation_vec3();
        let eff = LiveSixDofEffector {
            upper_parent_idx: 2,
            upper_idx: 3,
            mid_idx: 4,
            end_idx: 5,
            source_offset_local: [0.0; 3],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: target_pos.to_array(),
            target_rot_canon_world: Some(target_rot.to_array()),
            end_live_rest_obj_rot: Quat::IDENTITY.to_array(),
            position_weight: 1.0,
            orientation_weight: 1.0,
            end_neutral_local_rot: [0.0, 0.0, 0.0, 1.0],
            max_wrist_deviation_deg: 85.0,
            align_mode: 2,
            forearm_roll_idx: 6,
            ..LiveSixDofEffector::default()
        };
        let mut solved = locals;
        assert_eq!(
            apply_live_six_dof_effectors(&mut solved, &objs, &pm, &[Some(eff), None, None, None]),
            1
        );
        let elbow_twist_deg = Quat::IDENTITY
            .angle_between(extract_axial_twist_quat(
                solved[4].rotation_quat(),
                Vec3::X,
            ))
            .to_degrees();
        let solved_objs = rebuild_sqt_objects(&parents, &solved);
        let helper_obj_twist_deg = signed_twist_rad(solved_objs[6].rotation_quat(), Vec3::X).to_degrees();
        let hand_obj_twist_deg = signed_twist_rad(solved_objs[5].rotation_quat(), Vec3::X).to_degrees();
        let helper_canon = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            solved_objs[6].rotation_quat(),
            Quat::IDENTITY.to_array(),
            rz_pi,
        );
        let helper_canon_twist_deg = signed_twist_rad((rz_pi.conjugate() * helper_canon).normalize(), Vec3::X).to_degrees();
        let hand_canon = crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot(
            solved_objs[5].rotation_quat(),
            Quat::IDENTITY.to_array(),
            rz_pi,
        );
        let ori_err_deg = hand_canon.angle_between(target_rot).to_degrees();
        let pos_err_mm = (solved_objs[5].translation_vec3() - target_pos).length() * 1000.0;
        assert!(
            elbow_twist_deg <= 20.5,
            "elbow hinge axial twist must be stripped <= 20 deg, got {elbow_twist_deg:.2} deg"
        );
        assert!(
            (helper_obj_twist_deg - 0.5 * hand_obj_twist_deg).abs() < 1.5
                && (helper_canon_twist_deg - 45.0).abs() < 1.5,
            "RB_R_ForeArmRoll must sit at 50% between elbow and wrist with zero double-counting: obj={helper_obj_twist_deg:.2} vs 0.5*hand={:.2}, canon={helper_canon_twist_deg:.2}",
            0.5 * hand_obj_twist_deg
        );
        assert!(
            ori_err_deg < 0.3 && pos_err_mm < 0.2,
            "independent twist+swing clamp must preserve exact hand target: ori_err={ori_err_deg:.3}deg pos_err={pos_err_mm:.3}mm"
        );
    }

    #[test]
    fn align_normal_bottle_probe_and_continuous_swivel_stroke_sweep() {
        let parents: [i16; 7] = [-1, 0, 1, 2, 3, 4, 4];
        let mut locals = [RageTransformV::IDENTITY; 7];
        locals[1].translation = [0.0, 0.0, 1.32, 0.0];
        locals[2].translation = [-0.04, 0.0, 0.06, 0.0];
        locals[3].translation = [-0.14, 0.0, 0.0, 0.0];
        locals[3].rotation = Quat::from_rotation_z(-35.0_f32.to_radians()).to_array();
        locals[4].translation = [-0.28, 0.0, 0.0, 0.0];
        locals[4].rotation = Quat::from_rotation_z(-45.0_f32.to_radians()).to_array();
        locals[5].translation = [-0.25, 0.0, 0.0, 0.0];
        locals[6].translation = [-0.125, 0.0, 0.0, 0.0]; // RB_R_ForeArmRoll
        let objs = rebuild_sqt_objects(&parents, &locals);
        let pm = RageMat34V::IDENTITY;
        let rz_pi = Quat::from_rotation_z(core::f32::consts::PI);

        let src_rot = Quat::from_rotation_z(165.0_f32.to_radians());
        let src_off = [-0.098_f32, -0.117, -0.044];
        let target_rot = (Quat::from_rotation_x(20.0_f32.to_radians())
            * Quat::from_rotation_y(-30.0_f32.to_radians())
            * Quat::from_rotation_z(40.0_f32.to_radians()))
        .normalize();

        let shoulder = objs[3].translation_vec3();
        let mut prev_elbow: Option<Vec3> = None;
        let mut prev_hand: Option<Vec3> = None;
        let mut prev_psi_log = 0.0_f32;
        let mut prev_swivel = 0.0_f32;
        let mut max_elbow_jump_mm = 0.0_f32;
        let mut jump_detail = String::new();

        for frame in 0..180 {
            let u = frame as f32 / 179.0;
            let phase = (u * core::f32::consts::TAU).sin();
            let target_tip = shoulder + Vec3::new(0.14, 0.24 + 0.08 * phase, -0.04 + 0.06 * u);
            let mut eff = LiveSixDofEffector {
                upper_parent_idx: 2,
                upper_idx: 3,
                mid_idx: 4,
                end_idx: 5,
                source_offset_local: src_off,
                source_rot_local: src_rot.to_array(),
                target_world: target_tip.to_array(),
                target_rot_canon_world: Some(target_rot.to_array()),
                end_live_rest_obj_rot: Quat::IDENTITY.to_array(),
                position_weight: 1.0,
                orientation_weight: 1.0,
                prev_swivel_hint_rad: prev_swivel,
                max_wrist_deviation_deg: SIX_DOF_DEFAULT_MAX_WRIST_DEVIATION_DEG,
                min_elbow_interior_deg: SIX_DOF_DEFAULT_MIN_ELBOW_INTERIOR_DEG,
                end_distal_axis_local: [-1.0, 0.0, 0.0],
                align_mode: 1,
                forearm_roll_idx: 6,
                ..LiveSixDofEffector::default()
            };
            let mut work = locals;
            let mut swivels = [0.0f32; 4];
            assert_eq!(
                apply_live_six_dof_effectors_with_swivels(
                    &mut work,
                    &objs,
                    &pm,
                    &[Some(eff), None, None, None],
                    &mut swivels,
                ),
                1
            );
            prev_swivel = swivels[0];
            let (post_swing_rad, post_twist_rad) = decompose_wrist_swing_and_twist(
                work[5].rotation_quat(),
                Quat::IDENTITY,
                Some(Vec3::NEG_X),
            );
            assert!(
                post_swing_rad.to_degrees() < SIX_DOF_DEFAULT_MAX_WRIST_DEVIATION_DEG - 0.1
                    && post_twist_rad.abs().to_degrees() < SIX_DOF_MAX_AXIAL_PRONATION_DEG - 0.1,
                "frame {frame}: AlignNormal free-roll must stay strictly inside wrist limits (swing={:.2} deg, twist={:.2} deg)",
                post_swing_rad.to_degrees(),
                post_twist_rad.to_degrees()
            );

            let solved_objs = rebuild_sqt_objects(&parents, &work);
            let hand_pos = solved_objs[5].translation_vec3();
            let hand_canon = live_object_rot_to_canonical_world_rot(
                solved_objs[5].rotation_quat(),
                Quat::IDENTITY.to_array(),
                rz_pi,
            );
            let solved_tip = hand_pos + hand_canon.mul_vec3(Vec3::from_array(src_off));
            let tip_err_mm = (solved_tip - target_tip).length() * 1000.0;
            let solved_axis = (hand_canon * src_rot).mul_vec3(Vec3::Y).normalize();
            let expected_axis = target_rot.mul_vec3(Vec3::Y).normalize();
            let axis_err_deg = solved_axis
                .dot(expected_axis)
                .clamp(-1.0, 1.0)
                .acos()
                .to_degrees();
            assert!(
                tip_err_mm < 1.0,
                "frame {frame}: AlignNormal bottle probe tip_err={tip_err_mm:.3} mm >= 1.0 mm"
            );
            assert!(
                axis_err_deg < 0.5,
                "frame {frame}: AlignNormal axis_err={axis_err_deg:.3} deg >= 0.5 deg"
            );

            let elbow_pos = solved_objs[4].translation_vec3();
            if let (Some(pe), Some(ph)) = (prev_elbow, prev_hand) {
                let dj = (elbow_pos - pe).length() * 1000.0;
                if dj > max_elbow_jump_mm {
                    max_elbow_jump_mm = dj;
                    let hj = (hand_pos - ph).length() * 1000.0;
                    jump_detail = format!(
                        "frame={frame} psi={:.2}->{:.2} deg hand_jump={hj:.2} mm",
                        prev_psi_log.to_degrees(),
                        swivels[0].to_degrees()
                    );
                }
            }
            prev_elbow = Some(elbow_pos);
            prev_hand = Some(hand_pos);
            prev_psi_log = swivels[0];
            eff.prev_swivel_hint_rad = prev_swivel;
            let _ = eff;
        }
        assert!(
            max_elbow_jump_mm < 15.0,
            "continuous C1 swivel must move elbow smoothly across 60-frame sweep, max jump={max_elbow_jump_mm:.2} mm ({jump_detail})"
        );
    }

    #[test]
    fn rb_forearm_roll_scale_parent_and_non_identity_neutral_zero_double_count() {
        // Hierarchy: 0=root, 1=spine3, 2=clavicle, 3=upper, 4=forearm, 5=hand,
        // 6=SCALE_R_Forearm (parent 4), 7=RB_R_ForeArmRoll (parent 6 -> SKEL_R_Forearm).
        let parents: [i16; 8] = [-1, 0, 1, 2, 3, 4, 4, 6];
        let mut locals = [RageTransformV::IDENTITY; 8];
        locals[1].translation = [0.0, 0.0, 0.92, 0.0];
        locals[2].translation = [0.0, 0.0, 0.46, 0.0];
        locals[3].translation = [0.18, 0.0, 0.0, 0.0];
        locals[3].rotation = Quat::from_rotation_z(45.0_f32.to_radians()).to_array();
        locals[4].translation = [0.25, 0.0, 0.0, 0.0];
        let mid_neutral = Quat::from_rotation_z(-45.0_f32.to_radians());
        // Pre-twist forearm by -55 deg relative to mid_neutral.
        locals[4].rotation = (mid_neutral * Quat::from_rotation_x(-55.0_f32.to_radians()))
            .normalize()
            .to_array();
        locals[5].translation = [0.25, 0.0, 0.0, 0.0];
        locals[6].translation = [0.0, 0.0, 0.0, 0.0]; // SCALE_R_Forearm at elbow
        locals[7].translation = [0.125, 0.0, 0.0, 0.0]; // RB_R_ForeArmRoll at 50% forearm

        let objs = rebuild_sqt_objects(&parents, &locals);
        let pm = RageMat34V::IDENTITY;
        let rz_pi = Quat::from_rotation_z(core::f32::consts::PI);

        // Request +80 deg axial pronation.
        let target_rot = (rz_pi * Quat::from_rotation_x(80.0_f32.to_radians())).normalize();
        let eff = LiveSixDofEffector {
            upper_parent_idx: 2,
            upper_idx: 3,
            mid_idx: 4,
            end_idx: 5,
            target_world: objs[5].translation_vec3().to_array(),
            target_rot_canon_world: Some(target_rot.to_array()),
            end_live_rest_obj_rot: Quat::IDENTITY.to_array(),
            position_weight: 1.0,
            orientation_weight: 1.0,
            mid_neutral_local_rot: mid_neutral.to_array(),
            end_neutral_local_rot: [0.0, 0.0, 0.0, 1.0],
            max_wrist_deviation_deg: 85.0,
            align_mode: 2,
            forearm_roll_idx: 7,
            ..LiveSixDofEffector::default()
        };
        let mut solved = locals;
        assert_eq!(
            apply_live_six_dof_effectors(&mut solved, &objs, &pm, &[Some(eff), None, None, None]),
            1
        );
        let mid_twist_delta_deg = signed_twist_rad(
            (extract_axial_twist_quat(mid_neutral, Vec3::X).conjugate()
                * extract_axial_twist_quat(solved[4].rotation_quat(), Vec3::X))
            .normalize(),
            Vec3::X,
        )
        .abs()
        .to_degrees();
        assert!(
            mid_twist_delta_deg <= 20.5,
            "elbow twist relative to mid_neutral must stay <= 20 deg, got {mid_twist_delta_deg:.2} deg"
        );
        let solved_objs = rebuild_sqt_objects(&parents, &solved);
        let rb_obj_twist_deg = signed_twist_rad(solved_objs[7].rotation_quat(), Vec3::X).to_degrees();
        let hand_obj_twist_deg = signed_twist_rad(solved_objs[5].rotation_quat(), Vec3::X).to_degrees();
        let rb_canon = live_object_rot_to_canonical_world_rot(
            solved_objs[7].rotation_quat(),
            Quat::IDENTITY.to_array(),
            rz_pi,
        );
        let rb_canon_twist_deg = signed_twist_rad((rz_pi.conjugate() * rb_canon).normalize(), Vec3::X).to_degrees();
        assert!(
            (rb_obj_twist_deg - 0.5 * hand_obj_twist_deg).abs() < 1.5
                && (rb_canon_twist_deg - 40.0).abs() < 1.5,
            "RB_R_ForeArmRoll (via SCALE_R_Forearm) must sit at 50% of 80 deg: obj={rb_obj_twist_deg:.2} vs 0.5*hand={:.2}, canon={rb_canon_twist_deg:.2}",
            0.5 * hand_obj_twist_deg
        );
        let hand_canon = live_object_rot_to_canonical_world_rot(
            solved_objs[5].rotation_quat(),
            Quat::IDENTITY.to_array(),
            rz_pi,
        );
        assert!(hand_canon.angle_between(target_rot).to_degrees() < 0.3);
    }

    #[test]
    fn pass1_pelvis_axial_plus_pass2_foot_pins_stay_planted_within_half_mm() {
        let parents: [i16; 5] = [-1, 0, 1, 2, 3]; // 0=root, 1=pelvis, 2=thigh, 3=calf, 4=foot
        let mut locals = [RageTransformV::IDENTITY; 5];
        locals[1].translation = [0.0, 0.0, 0.92, 0.0];
        locals[2].translation = [-0.10, 0.0, -0.04, 0.0];
        locals[3].translation = [0.0, -0.02, -0.43, 0.0];
        locals[4].translation = [0.0, 0.02, -0.43, 0.0];
        let objs0 = rebuild_sqt_objects(&parents, &locals);
        let pm = RageMat34V::IDENTITY;
        let rz_pi = Quat::from_rotation_z(core::f32::consts::PI);

        let foot_target = objs0[4].translation_vec3();
        let knee_pole = objs0[3].translation_vec3() + Vec3::new(0.0, -0.35, 0.0);
        let pel_target_world = objs0[1].translation_vec3() + Vec3::new(0.04, 0.03, -0.10);
        let pel_target_rot = (rz_pi * Quat::from_euler(glam::EulerRot::XYZ, 0.18, -0.12, 0.20)).normalize();

        let ax_pelvis = LiveAxialEffector {
            parent_idx: 0,
            bone_idx: 1,
            is_pelvis: true,
            align_mode: 2,
            source_offset_local: [0.0; 3],
            source_rot_local: [0.0, 0.0, 0.0, 1.0],
            target_world: pel_target_world.to_array(),
            target_rot_canon_world: Some(pel_target_rot.to_array()),
            live_rest_obj_rot: Quat::IDENTITY.to_array(),
            position_weight: 1.0,
            orientation_weight: 1.0,
        };
        let foot_pin = LiveTwoBoneIkPin {
            upper_parent_idx: 1,
            upper_idx: 2,
            mid_idx: 3,
            end_idx: 4,
            target_world: foot_target.to_array(),
            pole_world: knee_pole.to_array(),
            weight: 1.0,
            keep_end_level: false,
        };

        // Pass 1: apply pelvis axial effector + rebuild FK.
        assert_eq!(
            apply_live_pelvis_axial_effectors(&mut locals, &objs0, &pm, &[None, Some(ax_pelvis), None]),
            1
        );
        let objs1 = rebuild_sqt_objects(&parents, &locals);
        // Pass 2: non-pelvis axial is no-op on pelvis; 2-bone foot pin solves on updated hips.
        assert_eq!(
            apply_live_non_pelvis_axial_effectors(&mut locals, &objs1, &pm, &[None, Some(ax_pelvis), None]),
            0
        );
        assert_eq!(
            apply_live_two_bone_ik_pins(&mut locals, &objs1, &pm, &[Some(foot_pin), None, None, None]),
            1
        );
        let objs2 = rebuild_sqt_objects(&parents, &locals);
        let foot_err_mm = (objs2[4].translation_vec3() - foot_target).length() * 1000.0;
        assert!(
            foot_err_mm < 0.5,
            "planted foot must stay within < 0.5 mm after Pass-1 pelvis shift/rotate + Pass-2 IK, got {foot_err_mm:.4} mm"
        );
        let pel_err_mm = (objs2[1].translation_vec3() - pel_target_world).length() * 1000.0;
        assert!(pel_err_mm < 0.5, "pelvis target error={pel_err_mm:.4} mm");
    }

    #[test]
    fn apply_live_axial_effectors_align_normal_with_nonzero_source_rot() {
        let parents: [i16; 2] = [-1, 0];
        let mut locals = [RageTransformV::IDENTITY; 2];
        locals[1].translation = [0.0, 0.0, 1.55, 0.0];
        let objs = rebuild_sqt_objects(&parents, &locals);
        let pm = RageMat34V::IDENTITY;
        let rz_pi = Quat::from_rotation_z(core::f32::consts::PI);

        for angle_deg in [90.0_f32, 165.0_f32] {
            let src_rot = Quat::from_rotation_z(angle_deg.to_radians());
            let target_rot = (Quat::from_rotation_x(28.0_f32.to_radians())
                * Quat::from_rotation_y(-40.0_f32.to_radians())
                * Quat::from_rotation_z(75.0_f32.to_radians()))
            .normalize();
            let eff = LiveAxialEffector {
                parent_idx: 0,
                bone_idx: 1,
                is_pelvis: false,
                align_mode: 1,
                source_offset_local: [0.0; 3],
                source_rot_local: src_rot.to_array(),
                target_world: [0.0, 0.0, 1.55],
                target_rot_canon_world: Some(target_rot.to_array()),
                live_rest_obj_rot: Quat::IDENTITY.to_array(),
                position_weight: 0.0,
                orientation_weight: 1.0,
            };
            let mut work = locals;
            assert_eq!(
                apply_live_axial_effectors(&mut work, &objs, &pm, &[Some(eff), None, None]),
                1
            );
            let solved_objs = rebuild_sqt_objects(&parents, &work);
            let bone_canon = live_object_rot_to_canonical_world_rot(
                solved_objs[1].rotation_quat(),
                Quat::IDENTITY.to_array(),
                rz_pi,
            );
            let got_axis = (bone_canon * src_rot).mul_vec3(Vec3::Y).normalize();
            let want_axis = target_rot.mul_vec3(Vec3::Y).normalize();
            let err_deg = 2.0
                * ((got_axis - want_axis).length() * 0.5)
                    .clamp(0.0, 1.0)
                    .asin()
                    .to_degrees();
            assert!(
                err_deg < 0.01,
                "AlignNormal axial with src_rot={angle_deg} deg must match +Y within < 0.01 deg, got {err_deg:.5} deg"
            );
        }
    }

    #[test]
    fn pre_ik_actor_pose_table_seqlock_round_trip() {
        let queue = CrSkeletonWriteQueue::new();
        let skel_ptr = 0x1234_5678usize;
        let actor = EntityHandle::new(7, 1);
        let rest = DEFAULT_CANON_TO_REST_OBJ_ROT;

        assert!(queue.publish_tick(42, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor,
                cr_skeleton_ptr: skel_ptr,
                expected_bone_count: 2,
                skel_scale: 1.0,
                pre_ik_slot_idx: 0,
                canonical_sample_bones: vec![
                    (backlot_bridge::bones::SKEL_ROOT, 0, rest),
                    (backlot_bridge::bones::SKEL_R_HAND, 1, rest),
                ],
                ..Default::default()
            });
        }));

        let mut objs = [RageTransformV::IDENTITY; 2];
        objs[1].translation = [0.25, 0.40, 1.15, 0.0];
        let snap_guard = queue.acquire_snapshot();
        assert!(snap_guard.record_pre_ik_pose(skel_ptr, 2, &objs, &RageMat34V::IDENTITY));
        drop(snap_guard);

        let mut out = Vec::new();
        let tick = queue
            .read_pre_ik_pose(skel_ptr, &mut out)
            .expect("pre-IK pose present");
        assert_eq!(tick, 42);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, backlot_bridge::bones::SKEL_ROOT);
        assert_eq!(out[1].0, backlot_bridge::bones::SKEL_R_HAND);
        assert!((out[1].1.position[0] - 0.25).abs() < 1e-5);
        assert!((out[1].1.position[1] - 0.40).abs() < 1e-5);
        assert!((out[1].1.position[2] - 1.15).abs() < 1e-5);
    }

    #[test]
    fn epic34_stage1_handles_bones_above_256_and_multi_task_expression_frames() {
        // Verify all 3 Spike 0.2 Stage-1 fixes:
        // 1. Right-arm bone indices >= 256 (`280, 281, 282`) and facial bones (`800`) are tracked
        //    in the 1,280-bit `Stage1BoneMask` and properly skipped in Stage 2 (`pre_skin_written == 0`).
        // 2. An early 0-write expression sub-task (e.g. facial-only node) never locks out the
        //    subsequent body `.yed` expression sub-task on the same frame.
        // 3. Distinct `crFrame` buffers on the same tick each receive `Override` layers cleanly.
        let layout = CrFrameLayoutSpec::rdr2_rage8();
        let total_bones = 1050usize;
        let skel_ptr = 0x7FF6_5500_0000usize;
        let q_arm = Quat::from_rotation_x(0.42).normalize();
        let q_hand = Quat::from_rotation_x(0.55).normalize();

        let mk_write = |bone_index: u16, q: Quat| ResolvedBoneWrite {
            bone_index,
            engine_bone_id: bone_index,
            local_rotation: Some(q.to_array()),
            local_translation: None,
            local_scale: None,
            rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            rest_local_pos: [0.0; 3],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            weight: 1.0,
            apply_translation: false,
        };

        let layer = ResolvedPoseLayer {
            layer_id: 1,
            priority: 10,
            pass: CrSkeletonPassOrder::PostAnimPreSkinning,
            mode: PoseLayerMode::Override,
            retarget: PoseRetargetMode::CanonicalDelta,
            weight: 1.0,
            canon_to_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            writes: vec![
                mk_write(280, q_arm),
                mk_write(281, q_arm),
                mk_write(282, q_hand),
                mk_write(800, q_hand),
            ],
        };

        let queue = CrSkeletonWriteQueue::new();
        assert!(queue.publish_tick(99, |actors| {
            actors.push(CrActorSkeletonOverride {
                actor: EntityHandle::new(66818, 1),
                cr_skeleton_ptr: skel_ptr,
                expected_bone_count: total_bones as u16,
                skel_scale: 1.0,
                resolved_layers: vec![layer],
                ..Default::default()
            });
        }));

        let sentinel_off = 0x100usize;
        let frame_size = sentinel_off + CR_FRAME_SENTINEL_RESERVE_BYTES;

        // Task 1: facial/cloth subset crFrame where none of {280, 281, 282, 800} are writable (0 writes).
        let mut buf_empty = vec![0u8; frame_size];
        buf_empty[sentinel_off..sentinel_off + 0x10].fill(0xFF);
        let mut pe_empty = vec![0u8; total_bones * layout.pose_entry_stride];
        for b in 0..total_bones {
            let base = b * layout.pose_entry_stride;
            for f in (0..12).step_by(2) {
                write_u16_le(&mut pe_empty, base + f, sentinel_off as u16);
            }
        }
        let (m0, r0) = queue.try_apply_pre_expression_cr_frame(
            skel_ptr,
            total_bones as u32,
            &layout,
            &mut buf_empty,
            Some(&pe_empty),
            None,
            0,
        );
        assert!(m0);
        assert_eq!(r0.dofs_written, 0);

        // Task 2: main body `.yed` crFrame containing writable slots for bones 280, 281, 282, 800!
        let mut buf_body = vec![0u8; frame_size];
        buf_body[sentinel_off..sentinel_off + 0x10].fill(0xFF);
        let mut pe_body = pe_empty.clone();
        for (slot, &b_idx) in [280usize, 281, 282, 800].iter().enumerate() {
            let off = (slot * 0x10) as u16;
            write_vec4_le(&mut buf_body, off as usize, [0.0, 0.0, 0.0, 1.0]);
            let base = b_idx * layout.pose_entry_stride;
            write_u16_le(&mut pe_body, base + 0x02, off); // rot_read
            write_u16_le(&mut pe_body, base + 0x08, off); // rot_write
        }
        let (m1, r1) = queue.try_apply_pre_expression_cr_frame(
            skel_ptr,
            total_bones as u32,
            &layout,
            &mut buf_body,
            Some(&pe_body),
            None,
            0,
        );
        assert!(m1);
        assert_eq!(
            r1.dofs_written, 4,
            "body expression task after 0-write sub-task must write all 4 bones >= 256"
        );
        assert!(r1.all_pre_skin_covered);
        assert!(
            Quat::from_array(read_vec4_le(&buf_body, 0x20)).angle_between(q_hand) < 1e-4,
            "SKEL_R_Hand (idx=282) must be written pre-expression into crFrame"
        );

        // Task 3: distinct crFrame buffer on the SAME tick must also receive Override writes!
        let mut buf_body_2 = vec![0u8; frame_size];
        buf_body_2[sentinel_off..sentinel_off + 0x10].fill(0xFF);
        for slot in 0..4usize {
            write_vec4_le(&mut buf_body_2, slot * 0x10, [0.0, 0.0, 0.0, 1.0]);
        }
        let (m2, r2) = queue.try_apply_pre_expression_cr_frame(
            skel_ptr,
            total_bones as u32,
            &layout,
            &mut buf_body_2,
            Some(&pe_body),
            None,
            0,
        );
        assert!(m2);
        assert_eq!(
            r2.dofs_written, 4,
            "distinct crFrame buffer on same frame must also receive Override layers"
        );

        // Stage 2: must recognize ALL 4 bones >= 256 via 1,280-bit Stage1BoneMask -> 0 Stage-2 writes!
        let mut locals = vec![RageTransformV::IDENTITY; total_bones];
        locals[280].rotation = read_vec4_le(&buf_body, 0x00);
        locals[281].rotation = read_vec4_le(&buf_body, 0x10);
        locals[282].rotation = read_vec4_le(&buf_body, 0x20);
        locals[800].rotation = read_vec4_le(&buf_body, 0x30);
        let st2 = queue.try_apply_stage2_for_transform_v_skeleton(
            skel_ptr,
            total_bones as u32,
            true,
            &mut locals,
        );
        assert!(st2.matched && st2.pre_expr_ran);
        assert_eq!(
            st2.pre_skin_written, 0,
            "Stage 2 must NOT overwrite bones >= 256 already written in Stage 1"
        );
    }
}
