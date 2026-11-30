//! Engine-agnostic `crSkeleton` & RAGE 8/9 hook contracts for pose propagation,
//! physics/cloth bone preservation, cloth collider injection, and Euphoria handoff.

use backlot_bridge::{EntityHandle, SkeletonMetrics, TransformPod};

/// Row-major 3x4 affine bone transform matrix (`48` bytes) used internally by Backlot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrBoneMatrix3x4 {
    pub rows: [[f32; 4]; 3],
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
