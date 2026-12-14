//! Signature-driven live `rage::crSkeleton` reader and `iced-x86` W^X detour on
//! `rage::crSkeleton::Update` for RDR2 (RAGE 8) and future GTA VI (RAGE 9).
//!
//! Safety invariants:
//! - Zero hardcoded RVAs: `crSkeleton::Update` is discovered via unique `SignatureChain` scan,
//!   and `handle_to_entity_ptr` is resolved by disassembling the extracted
//!   `GET_ENTITY_BONE_INDEX_BY_NAME` native handler.
//! - Zero allocations, zero locks, and zero `crSkeletonData` pointer-chasing inside the
//!   worker-thread `crSkeleton::Update` hook; all bone indices & rest-pose quaternions are
//!   pre-resolved on the script fiber and published through [`CrSkeletonWriteQueue`].
//! - 1-atomic (~3 ns) fast exit when no actors have active pose overrides.
//! - Every live memory dereference is wrapped in MSVC SEH (`crate::seh::try_seh`) and
//!   `std::panic::catch_unwind`.

#[cfg(target_os = "windows")]
use std::sync::atomic::AtomicU64;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use backlot_scan::{scan_unique_fast, AobPattern, PeImageView, SignatureChain};
use serde::{Deserialize, Serialize};

#[cfg(target_os = "windows")]
use crate::cr_skeleton::{
    apply_live_non_pelvis_axial_effectors, apply_live_pelvis_axial_effectors,
    apply_live_pelvis_offset, apply_live_six_dof_effectors_with_swivels,
    apply_live_two_bone_ik_pins, compute_live_rest_object_rotations,
    resolve_arm_torso_self_collision, RageTransformV, SelfCollisionArmIndices,
    Stage2SkeletonApplyResult, CR_FRAME_SENTINEL_RESERVE_BYTES, MAX_ELBOW_TWIST_MILLIDEG,
    SIX_DOF_WRIST_CLAMPED_TOTAL,
};
#[cfg(any(target_os = "windows", test))]
pub(crate) use crate::cr_skeleton::live_object_rot_to_canonical_world_rot;
use crate::{
    cr_skeleton::{
        CrFrameLayoutSpec, CrSkeletonWriteQueue, LiveRestBone, RageMat34V, SkeletonLayoutSpec,
        SkeletonTransformFormat,
    },
    detour::disassemble_x64_slice,
    native_invoker::extract_canonical_native_handlers_from_pe,
    rdr2_natives,
};
use backlot_bridge::TransformPod;

/// Discovered live RVAs for `crSkeleton` reading and hooking (never hardcoded).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DiscoveredCrSkeletonSymbols {
    pub cr_skeleton_update_rva: u64,
    pub cr_frame_fast_pose_rva: u64,
    pub handle_to_entity_rva: u64,
}

/// Discovered live RVAs for Stage 1 pre-expression `crFrame` worker tasks (never hardcoded).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DiscoveredCrFrameSymbols {
    pub exprs_task_rva: u64,
    pub expr_task_rva: u64,
    pub pose_task_rva: u64,
}

/// Live telemetry counters for the installed `crSkeleton::Update` + Stage 1 `crFrame` detours.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct CrSkeletonHookStats {
    pub installed: bool,
    pub pre_expr_installed: bool,
    pub write_enabled: bool,
    pub update_va: u64,
    pub handle_to_entity_va: u64,
    pub total_update_calls: u64,
    pub matched_update_calls: u64,
    pub bones_written_total: u64,
    pub post_facial_bones_written: u64,
    pub pre_expr_calls: u64,
    pub pre_expr_dofs_written: u64,
    pub self_collision_pushouts: u64,
    pub ik_pins_solved_total: u64,
    pub six_dof_effectors_solved: u64,
    pub six_dof_wrist_clamped_count: u64,
    pub max_elbow_twist_deg: f32,
    pub seh_faults: u64,
}

/// Read-only snapshot of a live entity's `crSkeleton` captured safely on the script fiber.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveEntitySkeletonSnapshot {
    pub entity_id: i32,
    pub entity_ptr: usize,
    pub cr_skeleton_ptr: usize,
    pub transforms_ptr: usize,
    pub parent_matrix_ptr: usize,
    pub num_sub_skeletons: u32,
    pub total_bones: u32,
    pub skel_scale: f32,
    pub parent_matrix: Option<RageMat34V>,
    /// Per composite sub-skeleton `(sub_index, bone_count, attach_bone_index)`.
    pub sub_skeleton_attachments: Vec<(u32, u16, u16)>,
    pub rest_bones: Vec<LiveRestBone>,
    /// Current local-space rotation `[x, y, z, w]` of each bone read from `m_Transforms[0..N]`.
    pub local_rotations: Vec<[f32; 4]>,
    /// Current local-space translation `[x, y, z]` of each bone read from `m_Transforms[0..N]`.
    pub local_positions: Vec<[f32; 3]>,
    /// Current object-space translation `[x, y, z]` of each bone read from `m_Transforms[N + i]`.
    pub object_positions: Vec<[f32; 3]>,
}

impl LiveEntitySkeletonSnapshot {
    /// Compute world-space position of `bone_index` by multiplying `parent_matrix` with
    /// `object_positions[bone_index]`.
    pub fn bone_world_pos(&self, bone_index: usize) -> Option<[f32; 3]> {
        let obj = *self.object_positions.get(bone_index)?;
        let pm = self.parent_matrix?;
        let wx = pm.right[0] * obj[0] + pm.forward[0] * obj[1] + pm.up[0] * obj[2] + pm.pos[0];
        let wy = pm.right[1] * obj[0] + pm.forward[1] * obj[1] + pm.up[1] * obj[2] + pm.pos[1];
        let wz = pm.right[2] * obj[0] + pm.forward[2] * obj[1] + pm.up[2] * obj[2] + pm.pos[2];
        if wx.is_finite() && wy.is_finite() && wz.is_finite() {
            Some([wx, wy, wz])
        } else {
            None
        }
    }

    /// Find the first composite bone matching `engine_bone_id`.
    pub fn find_bone_by_engine_id(&self, engine_bone_id: u16) -> Option<&LiveRestBone> {
        self.rest_bones
            .iter()
            .find(|b| b.engine_bone_id == engine_bone_id)
    }

    /// Convert a bone's sub-skeleton-local `parent_index` into its composite bone index within
    /// `m_Transforms[0..total_bones]` (or `-1` for root bones).
    pub fn composite_parent_index(&self, composite_bone_index: u16) -> i16 {
        let target = composite_bone_index as usize;
        let Some(bone) = self.rest_bones.get(target) else {
            return -1;
        };
        let mut base = 0usize;
        for &(sub_i, sub_count, attach_bone) in &self.sub_skeleton_attachments {
            let count = sub_count as usize;
            if target >= base && target < base + count {
                let p_local = bone.parent_index;
                let resolved = if p_local >= 0 {
                    base + p_local as usize
                } else if sub_i > 0 {
                    attach_bone as usize
                } else {
                    return -1;
                };
                if resolved < self.rest_bones.len() && resolved != target {
                    return i16::try_from(resolved).unwrap_or(-1);
                }
                return -1;
            }
            base += count;
        }
        let p = bone.parent_index;
        if p >= 0 && (p as usize) < self.rest_bones.len() && (p as usize) != target {
            p
        } else {
            -1
        }
    }
}

/// RDR2 (RAGE 8) unique AoB signature chain for `rage::crSkeleton::Update(crSkeleton*)`
/// (distinguished from `crSkeleton::InverseUpdate` by the `4C 8B E2 ... 48 8D B9 D8 00 00 00 49 63 C2`
/// forward-hierarchy loop entry).
pub const RDR2_CR_SKELETON_UPDATE_SIG: SignatureChain = SignatureChain {
    symbol: "rdr2_cr_skeleton_update",
    patterns: &[
        // Exact retail RDR2 prologue + forward Update loop entry (100% unique vs InverseUpdate).
        "48 8B C4 48 89 58 08 48 89 68 10 48 89 70 18 48 89 78 20 41 54 41 56 41 57 48 81 EC B0 00 00 00 4C 8B 01 45 33 D2 8B B1 D0 00 00 00 4C 8B C9 0F 29 70 D8 0F 29 78 C8 44 0F 29 40 B8 44 0F 29 48 A8 44 0F 29 50 98 44 0F 29 58 88 8B 81 08 01 00 00 44 0F 29 64 24 40 44 0F 29 6C 24 30 44 0F 29 74 24 20 48 8D 14 40 44 0F 29 7C 24 10 48 C1 E2 04 49 03 D0 4C 8B E2 85 F6 0F 84 ?? ?? ?? ?? 48 8D B9 D8 00 00 00 49 63 C2 4D 8B 5C C1 10",
        // Patch-resilient fallback wildcarding stack size & struct offsets while keeping forward loop entry.
        "48 8B C4 48 89 58 08 48 89 68 10 48 89 70 18 48 89 78 20 41 54 41 56 41 57 48 81 EC ?? ?? ?? ?? 4C 8B 01 45 33 D2 8B B1 ?? ?? ?? ?? 4C 8B C9 ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? 8B 81 ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? ?? 4C 8B E2 85 F6 0F 84 ?? ?? ?? ?? 48 8D B9 ?? ?? ?? ?? 49 63 C2",
    ],
};

/// RDR2 (RAGE 8) unique AoB signature chain for `rage::crFrame::FastPoseAndUpdate(crSkeleton*, frame, accel)`,
/// the fused worker-thread pose + hierarchy evaluator executed for every animated ped/horse/animal.
pub const RDR2_CR_FRAME_FAST_POSE_SIG: SignatureChain = SignatureChain {
    symbol: "rdr2_cr_frame_fast_pose",
    patterns: &[
        // Exact retail RDR2 prologue + composite skeleton load (`m_NumSkeletonDatas`, `m_SkeletonDatas`, `m_Transforms`).
        "48 8B C4 48 89 58 10 48 89 48 08 55 56 57 41 54 41 55 41 56 41 57 48 81 EC E0 00 00 00 44 8B B1 D0 00 00 00 48 8D 71 10 4C 8B 11 48 8B EA",
        // Patch-resilient fallback wildcarding stack frame size & struct offsets.
        "48 8B C4 48 89 58 10 48 89 48 08 55 56 57 41 54 41 55 41 56 41 57 48 81 EC ?? ?? ?? ?? 44 8B B1 ?? ?? ?? ?? 48 8D 71 10 4C 8B 11 48 8B EA",
    ],
};

/// RDR2 (RAGE 8) unique AoB signature chain for `rage::crmtNodeExpressions::Task(sysTaskParameters&)`,
/// executed on `sysTaskManager` worker threads immediately before RAGE evaluates multi-expression
/// rigs (gunbelts, holsters, coat skirts, muscle/helper bones).
pub const RDR2_CRMT_NODE_EXPRESSIONS_TASK_SIG: SignatureChain = SignatureChain {
    symbol: "rdr2_crmt_node_expressions_task",
    patterns: &[
        "40 55 53 56 57 41 54 41 55 41 56 41 57 48 81 EC ?? ?? ?? ?? 48 8D 6C 24 20 48 8B 51 38",
    ],
};

/// RDR2 (RAGE 8) unique AoB signature chain for `rage::crmtNodeExpression::Task(sysTaskParameters&)`,
/// the single-expression variant evaluated on `sysTaskManager` worker threads.
pub const RDR2_CRMT_NODE_EXPRESSION_TASK_SIG: SignatureChain = SignatureChain {
    symbol: "rdr2_crmt_node_expression_task",
    patterns: &["40 55 48 81 EC ?? ?? ?? ?? 48 8D 6C 24 20 48 8B 41 50 0F 10 41 28"],
};

/// RDR2 (RAGE 8) unique AoB signature chain for `rage::crmtMotionTree::PoseTask(sysTaskParameters&)`,
/// the worker-thread task wrapper that invokes `crFrame::FastPoseAndUpdate`.
pub const RDR2_CRMT_MOTION_TREE_POSE_TASK_SIG: SignatureChain = SignatureChain {
    symbol: "rdr2_crmt_motion_tree_pose_task",
    patterns: &["48 89 5C 24 10 48 89 6C 24 18 56 57 41 56 48 83 EC 20 48 8B 71 28"],
};

fn scan_unique_sig_in_pe(pe: &PeImageView<'_>, sig: &SignatureChain) -> Result<u64, String> {
    let mut found: Option<u64> = None;
    let mut scan_notes = Vec::new();
    for sec in pe.sections.iter().filter(|s| s.is_executable()) {
        let Some((base_rva, slice)) = pe.section_slice(sec) else {
            continue;
        };
        for &pat_str in sig.patterns {
            let pat = AobPattern::parse(pat_str)
                .map_err(|e| format!("invalid {} pattern: {e}", sig.symbol))?;
            match scan_unique_fast(&pat, sig.symbol, slice) {
                Ok(off) => {
                    let candidate = u64::from(base_rva) + off as u64;
                    if found.is_some() {
                        return Err(format!("ambiguous {} match across sections", sig.symbol));
                    }
                    found = Some(candidate);
                    break;
                }
                Err(e) => {
                    scan_notes.push(format!(
                        "sec {} (rva=0x{:x}, len=0x{:x}): {e}",
                        sec.name,
                        base_rva,
                        slice.len()
                    ));
                }
            }
        }
    }
    found.ok_or_else(|| {
        format!(
            "failed to uniquely locate {} in PE ({})",
            sig.symbol,
            scan_notes.join("; ")
        )
    })
}

fn pe_slice_at_rva<'a>(pe: &'a PeImageView<'a>, rva: u64) -> Option<&'a [u8]> {
    for sec in &pe.sections {
        if let Some((base_rva, slice)) = pe.section_slice(sec) {
            let start = u64::from(base_rva);
            let end = start + slice.len() as u64;
            if rva >= start && rva < end {
                return Some(&slice[(rva - start) as usize..]);
            }
        }
    }
    None
}

fn resolve_handle_to_entity_rva(pe: &PeImageView<'_>) -> Result<u64, String> {
    // Resolve `handle_to_entity_ptr` by disassembling `GET_ENTITY_BONE_INDEX_BY_NAME`:
    // wrapper -> call impl_fn -> 1st call = ConvertBoneNameToId, 2nd call = handle_to_entity_ptr.
    let handlers = extract_canonical_native_handlers_from_pe(pe);
    let bone_name_entry = handlers
        .iter()
        .find(|e| e.hash == rdr2_natives::GET_ENTITY_BONE_INDEX_BY_NAME)
        .ok_or_else(|| {
            "GET_ENTITY_BONE_INDEX_BY_NAME not found in extracted native handlers".to_string()
        })?;
    let wrapper_code = pe_slice_at_rva(pe, bone_name_entry.handler_rva)
        .ok_or_else(|| "GET_ENTITY_BONE_INDEX_BY_NAME handler RVA out of bounds".to_string())?;
    let wrapper_insns = disassemble_x64_slice(wrapper_code, bone_name_entry.handler_rva, 24);
    let impl_rva = wrapper_insns
        .iter()
        .find_map(|l| l.call_target)
        .ok_or_else(|| "no callee found in GET_ENTITY_BONE_INDEX_BY_NAME wrapper".to_string())?;

    let impl_code = pe_slice_at_rva(pe, impl_rva)
        .ok_or_else(|| format!("impl callee 0x{impl_rva:x} out of bounds"))?;
    let impl_insns = disassemble_x64_slice(impl_code, impl_rva, 32);
    let mut direct_calls = impl_insns.iter().filter_map(|l| l.call_target);
    let _convert_bone_name_rva = direct_calls
        .next()
        .ok_or_else(|| "missing ConvertBoneNameToId call in bone-index impl".to_string())?;
    direct_calls
        .next()
        .ok_or_else(|| "missing handle_to_entity_ptr call in bone-index impl".to_string())
}

/// Discover `rage::crSkeleton::Update` and `handle_to_entity_ptr` RVAs directly from a parsed
/// host PE image (`RDR2.exe` dump or live mapped image) with zero hardcoded offsets.
pub fn discover_cr_skeleton_symbols_from_pe(
    pe: &PeImageView<'_>,
) -> Result<DiscoveredCrSkeletonSymbols, String> {
    // 1. Scan executable code sections for unique `crSkeleton::Update` & `crFrame::FastPoseAndUpdate`.
    let cr_skeleton_update_rva = scan_unique_sig_in_pe(pe, &RDR2_CR_SKELETON_UPDATE_SIG)?;
    let cr_frame_fast_pose_rva = scan_unique_sig_in_pe(pe, &RDR2_CR_FRAME_FAST_POSE_SIG)?;
    let handle_to_entity_rva = resolve_handle_to_entity_rva(pe)?;

    Ok(DiscoveredCrSkeletonSymbols {
        cr_skeleton_update_rva,
        cr_frame_fast_pose_rva,
        handle_to_entity_rva,
    })
}

/// Discover `crSkeleton` symbols directly from the live host PE image at `image_base`.
pub fn discover_live_cr_skeleton_symbols(
    image_base: u64,
) -> Result<DiscoveredCrSkeletonSymbols, String> {
    #[cfg(target_os = "windows")]
    {
        if image_base == 0 {
            return Err("live image_base is 0".into());
        }
        let reader = backlot_scan::memory::win32::Win32ProcessMemoryReader;
        let image = backlot_scan::dump_pe_module(&reader, image_base)
            .map_err(|e| format!("failed to read live PE at 0x{image_base:x}: {e}"))?;
        let pe = backlot_scan::PeImageView::parse(&image, true)
            .map_err(|e| format!("live PE parse failed: {e}"))?;
        match discover_cr_skeleton_symbols_from_pe(&pe) {
            Ok(syms) => Ok(syms),
            Err(err) => {
                let cached_upd = crate::shim_host::shim_get_detour_target(
                    backlot_bridge::DetourSlotId::CrSkeletonUpdate,
                );
                let cached_fp = crate::shim_host::shim_get_detour_target(
                    backlot_bridge::DetourSlotId::CrFrameFastPose,
                );
                if cached_upd > image_base && cached_fp > image_base {
                    let handle_to_entity_rva = resolve_handle_to_entity_rva(&pe)?;
                    Ok(DiscoveredCrSkeletonSymbols {
                        cr_skeleton_update_rva: cached_upd - image_base,
                        cr_frame_fast_pose_rva: cached_fp - image_base,
                        handle_to_entity_rva,
                    })
                } else {
                    Err(err)
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = image_base;
        Err("live crSkeleton symbol discovery is only supported on Windows".into())
    }
}

/// Discover Stage 1 pre-expression `crFrame` worker task RVAs (`crmtNodeExpressions::Task`,
/// `crmtNodeExpression::Task`, `crmtMotionTree::PoseTask`) directly from a parsed host PE image
/// with zero hardcoded RVAs.
pub fn discover_cr_frame_symbols_from_pe(
    pe: &PeImageView<'_>,
) -> Result<DiscoveredCrFrameSymbols, String> {
    let exprs_task_rva = scan_unique_sig_in_pe(pe, &RDR2_CRMT_NODE_EXPRESSIONS_TASK_SIG)?;
    let expr_task_rva = scan_unique_sig_in_pe(pe, &RDR2_CRMT_NODE_EXPRESSION_TASK_SIG)?;
    let pose_task_rva = scan_unique_sig_in_pe(pe, &RDR2_CRMT_MOTION_TREE_POSE_TASK_SIG)?;
    Ok(DiscoveredCrFrameSymbols {
        exprs_task_rva,
        expr_task_rva,
        pose_task_rva,
    })
}

/// Discover Stage 1 pre-expression `crFrame` task RVAs directly from the live host PE image at
/// `image_base`.
pub fn discover_live_cr_frame_symbols(image_base: u64) -> Result<DiscoveredCrFrameSymbols, String> {
    #[cfg(target_os = "windows")]
    {
        if image_base == 0 {
            return Err("live image_base is 0".into());
        }
        let reader = backlot_scan::memory::win32::Win32ProcessMemoryReader;
        let image = backlot_scan::dump_pe_module(&reader, image_base)
            .map_err(|e| format!("failed to read live PE at 0x{image_base:x}: {e}"))?;
        let pe = backlot_scan::PeImageView::parse(&image, true)
            .map_err(|e| format!("live PE parse failed: {e}"))?;
        match discover_cr_frame_symbols_from_pe(&pe) {
            Ok(syms) => Ok(syms),
            Err(err) => {
                let cached_exprs = crate::shim_host::shim_get_detour_target(
                    backlot_bridge::DetourSlotId::CrmtNodeExpressionsTask,
                );
                let cached_expr = crate::shim_host::shim_get_detour_target(
                    backlot_bridge::DetourSlotId::CrmtNodeExpressionTask,
                );
                if cached_exprs > image_base && cached_expr > image_base {
                    let pose_task_rva =
                        scan_unique_sig_in_pe(&pe, &RDR2_CRMT_MOTION_TREE_POSE_TASK_SIG)?;
                    Ok(DiscoveredCrFrameSymbols {
                        exprs_task_rva: cached_exprs - image_base,
                        expr_task_rva: cached_expr - image_base,
                        pose_task_rva,
                    })
                } else {
                    Err(err)
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = image_base;
        Err("live crFrame symbol discovery is only supported on Windows".into())
    }
}

/// Read-only inspection of a live entity's `crSkeleton` on the host RAGE script fiber.
/// Wrapped completely in MSVC SEH + `catch_unwind`.
pub fn read_live_entity_skeleton(
    handle_to_entity_va: u64,
    entity_id: i32,
    layout: &SkeletonLayoutSpec,
) -> Result<LiveEntitySkeletonSnapshot, String> {
    #[cfg(target_os = "windows")]
    {
        win32::read_live_entity_skeleton_win32(handle_to_entity_va, entity_id, layout)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (handle_to_entity_va, entity_id, layout);
        Err("live crSkeleton inspection is only supported on Windows".into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SkeletonIdentity {
    pub entity: u64,
    pub skeleton: usize,
    pub transforms: usize,
    pub count: u32,
    pub signature: u64,
}

/// Read only the owner, even while the drawable or skeleton is being rebuilt.
pub(crate) fn live_owner(va: u64, ped: i32) -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        win32::live_owner(va, ped)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (va, ped);
        None
    }
}

/// Validate a persistent fit independently of the 30-tick pose cache.
pub(crate) fn live_identity(
    handle_to_entity_va: u64,
    entity_id: i32,
    layout: &SkeletonLayoutSpec,
) -> Option<SkeletonIdentity> {
    #[cfg(target_os = "windows")]
    {
        win32::live_identity(handle_to_entity_va, entity_id, layout)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (handle_to_entity_va, entity_id, layout);
        None
    }
}

/// A missing rotation cannot be measured as identity. Keep the transform
/// accessor's degeneracy cutoff, and reject overflow before normalization.
#[cfg(any(target_os = "windows", test))]
#[inline]
fn sampled_object_rotation(raw: [f32; 4]) -> Option<glam::Quat> {
    let q = glam::Quat::from_array(raw);
    let norm_sq = q.length_squared();
    (norm_sq.is_finite() && norm_sq > 1e-12).then(|| q.normalize())
}

/// Fast per-tick sampler reading ONLY the requested `(canonical_bone_id, live_bone_index, live_rest_obj_rot)`
/// tuples from a live entity's `crSkeleton` `m_ObjectTransforms` + `m_ParentMatrix` (< 2 us per ped)
/// so `WorldSnapshot` reflects real live RAGE skeletons for IK, alignment, and anti-clipping.
pub fn sample_live_world_bones_fast(
    handle_to_entity_va: u64,
    entity_id: i32,
    layout: &SkeletonLayoutSpec,
    canonical_to_live_idx: &[(u16, u16, [f32; 4])],
) -> Option<Vec<(u16, TransformPod)>> {
    #[cfg(target_os = "windows")]
    {
        win32::sample_live_world_bones_fast_win32(
            handle_to_entity_va,
            entity_id,
            layout,
            canonical_to_live_idx,
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (
            handle_to_entity_va,
            entity_id,
            layout,
            canonical_to_live_idx,
        );
        None
    }
}

/// Raw lock-free snapshot of `crFrame` DOF writability captured across all expression tasks
/// (`crmtNodeExpressions::Task` / `crmtNodeExpression::Task`) for bone indices `0..1280` on a
/// watched `crSkeleton*`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RawCrFrameDofCensus {
    pub skeleton_ptr: usize,
    pub frame_size: u32,
    pub num_dofs: u32,
    pub has_pose_entries: bool,
    pub samples: u64,
    pub mover_trans_writable: bool,
    pub mover_rot_writable: bool,
    pub rot_writable_mask: [u64; 20],
    pub trans_writable_mask: [u64; 20],
}

/// Set the `crSkeleton*` pointer watched for live Stage-1 `crFrame` DOF census capture (`0` disables).
pub fn set_cr_frame_census_watch(skeleton_ptr: usize) {
    #[cfg(target_os = "windows")]
    {
        win32::set_cr_frame_census_watch(skeleton_ptr);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = skeleton_ptr;
    }
}

/// Read the latest Stage-1 `crFrame` DOF census captured for `skeleton_ptr`, if any samples landed.
pub fn read_cr_frame_census(skeleton_ptr: usize) -> Option<RawCrFrameDofCensus> {
    #[cfg(target_os = "windows")]
    {
        win32::read_cr_frame_census(skeleton_ptr)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = skeleton_ptr;
        None
    }
}

/// Query live telemetry for the `crSkeleton::Update` hook.
pub fn cr_skeleton_hook_stats() -> CrSkeletonHookStats {
    #[cfg(target_os = "windows")]
    {
        win32::stats()
    }
    #[cfg(not(target_os = "windows"))]
    {
        CrSkeletonHookStats::default()
    }
}

/// Enable or disable live bone writes inside the installed `crSkeleton::Update` hook without
/// uninstalling the detour (useful for safe A/B testing over IPC).
pub fn set_cr_skeleton_hook_write_enabled(enabled: bool) {
    #[cfg(target_os = "windows")]
    {
        win32::set_write_enabled(enabled);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled;
    }
}

/// Fast-path flag updated by the script fiber so `crSkeleton::Update` skips `RwLock::try_read`
/// completely (~2 ns) whenever zero actors have active pose overrides.
pub fn set_cr_skeleton_has_active_overrides(active: bool) {
    HAS_ACTIVE_OVERRIDES.store(active, Ordering::Release);
}

/// Active W^X `iced-x86` detours on `rage::crSkeleton::Update`, `rage::crFrame::FastPoseAndUpdate`,
/// and optionally Stage 1 `crmtNodeExpressions::Task` + `crmtNodeExpression::Task`.
#[derive(Debug)]
pub struct CrSkeletonUpdateDetour {
    update_va: u64,
    fast_pose_va: u64,
    handle_to_entity_va: u64,
    exprs_task_va: u64,
    expr_task_va: u64,
    #[cfg(target_os = "windows")]
    installed: Option<win32::InstalledCrSkeletonDetour>,
}

impl CrSkeletonUpdateDetour {
    /// Install detours on `crSkeleton::Update` and `crFrame::FastPoseAndUpdate` pointing at
    /// `queue` with data-driven `layout`.
    pub fn install(
        update_va: u64,
        fast_pose_va: u64,
        handle_to_entity_va: u64,
        layout: SkeletonLayoutSpec,
        queue: Arc<CrSkeletonWriteQueue>,
        write_enabled: bool,
    ) -> Result<Self, String> {
        Self::install_with_cr_frame(
            update_va,
            fast_pose_va,
            handle_to_entity_va,
            layout,
            None,
            queue,
            write_enabled,
        )
    }

    /// Install detours on `crSkeleton::Update` + `crFrame::FastPoseAndUpdate` AND optionally
    /// attach Stage 1 pre-expression `crFrame` detours `(exprs_task_va, expr_task_va, layout)`.
    ///
    /// If `cr_frame` is `Some` with an unverified [`CrFrameLayoutSpec`], Stage 1 detours fail
    /// closed (skipped cleanly while Stage 2 remains active).
    pub fn install_with_cr_frame(
        update_va: u64,
        fast_pose_va: u64,
        handle_to_entity_va: u64,
        layout: SkeletonLayoutSpec,
        cr_frame: Option<(u64, u64, CrFrameLayoutSpec)>,
        queue: Arc<CrSkeletonWriteQueue>,
        write_enabled: bool,
    ) -> Result<Self, String> {
        if !layout.is_verified() {
            return Err("refusing to install crSkeleton::Update hook with unverified layout".into());
        }
        if layout.transform_format != SkeletonTransformFormat::TransformV48 {
            return Err(format!(
                "unsupported transform format {:?} for crSkeleton::Update hook",
                layout.transform_format
            ));
        }
        let verified_cr_frame = cr_frame.filter(|(e1, e2, spec)| {
            spec.is_verified() && (*e1 != 0 || *e2 != 0)
        });
        #[cfg(target_os = "windows")]
        {
            let installed = win32::InstalledCrSkeletonDetour::install(
                update_va,
                fast_pose_va,
                handle_to_entity_va,
                layout,
                verified_cr_frame,
                queue,
                write_enabled,
            )?;
            let (exprs_task_va, expr_task_va) = verified_cr_frame
                .map(|(e1, e2, _)| (e1, e2))
                .unwrap_or((0, 0));
            Ok(Self {
                update_va,
                fast_pose_va,
                handle_to_entity_va,
                exprs_task_va,
                expr_task_va,
                installed: Some(installed),
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (
                update_va,
                fast_pose_va,
                handle_to_entity_va,
                layout,
                verified_cr_frame,
                queue,
                write_enabled,
            );
            Err("CrSkeletonUpdateDetour is only supported on Windows".into())
        }
    }

    /// Attach optional Stage 1 pre-expression `crFrame` detours onto an already-installed
    /// [`CrSkeletonUpdateDetour`]. Fails closed if `cr_frame_layout` is unverified.
    pub fn attach_cr_frame_detours(
        &mut self,
        exprs_task_va: u64,
        expr_task_va: u64,
        cr_frame_layout: CrFrameLayoutSpec,
    ) -> Result<(), String> {
        if !cr_frame_layout.is_verified() {
            return Err("refusing to install crFrame detours with unverified CrFrameLayoutSpec".into());
        }
        if exprs_task_va == 0 && expr_task_va == 0 {
            return Err("both exprs_task_va and expr_task_va are 0".into());
        }
        #[cfg(target_os = "windows")]
        {
            let Some(inst) = self.installed.as_mut() else {
                return Err("CrSkeletonUpdateDetour is not installed".into());
            };
            inst.attach_cr_frame_detours(exprs_task_va, expr_task_va, cr_frame_layout)?;
            self.exprs_task_va = exprs_task_va;
            self.expr_task_va = expr_task_va;
            Ok(())
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (exprs_task_va, expr_task_va, cr_frame_layout);
            Err("CrSkeletonUpdateDetour is only supported on Windows".into())
        }
    }

    pub fn update_va(&self) -> u64 {
        self.update_va
    }

    pub fn fast_pose_va(&self) -> u64 {
        self.fast_pose_va
    }

    pub fn handle_to_entity_va(&self) -> u64 {
        self.handle_to_entity_va
    }

    pub fn exprs_task_va(&self) -> u64 {
        self.exprs_task_va
    }

    pub fn expr_task_va(&self) -> u64 {
        self.expr_task_va
    }

    pub fn uninstall(&mut self) {
        #[cfg(target_os = "windows")]
        if let Some(mut det) = self.installed.take() {
            det.uninstall();
        }
        self.exprs_task_va = 0;
        self.expr_task_va = 0;
    }
}

impl Drop for CrSkeletonUpdateDetour {
    fn drop(&mut self) {
        self.uninstall();
    }
}

#[cfg(target_os = "windows")]
static TOTAL_UPDATE_CALLS: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static MATCHED_UPDATE_CALLS: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static BONES_WRITTEN_TOTAL: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static POST_FACIAL_BONES_WRITTEN: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static PRE_EXPR_CALLS: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static PRE_EXPR_DOFS_WRITTEN: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static SELF_COLLISION_PUSHOUTS: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static IK_PINS_SOLVED_TOTAL: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static SIX_DOF_EFFECTORS_SOLVED: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static SEH_FAULTS: AtomicU64 = AtomicU64::new(0);
#[cfg(target_os = "windows")]
static WRITE_ENABLED: AtomicBool = AtomicBool::new(false);
static HAS_ACTIVE_OVERRIDES: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "windows")]
mod win32 {
    #![allow(unsafe_code)]

    use core::ffi::c_void;
    use std::sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering},
        Arc, OnceLock, RwLock,
    };

    use super::{
        apply_live_non_pelvis_axial_effectors, apply_live_pelvis_axial_effectors,
        apply_live_pelvis_offset, apply_live_six_dof_effectors_with_swivels,
        apply_live_two_bone_ik_pins, compute_live_rest_object_rotations,
        resolve_arm_torso_self_collision, CrFrameLayoutSpec, CrSkeletonHookStats,
        CrSkeletonWriteQueue, LiveEntitySkeletonSnapshot, LiveRestBone, RageMat34V,
        RageTransformV, SelfCollisionArmIndices, SkeletonLayoutSpec, Stage2SkeletonApplyResult,
        TransformPod, BONES_WRITTEN_TOTAL, CR_FRAME_SENTINEL_RESERVE_BYTES, HAS_ACTIVE_OVERRIDES,
        IK_PINS_SOLVED_TOTAL, MATCHED_UPDATE_CALLS, MAX_ELBOW_TWIST_MILLIDEG,
        POST_FACIAL_BONES_WRITTEN, PRE_EXPR_CALLS, PRE_EXPR_DOFS_WRITTEN, SEH_FAULTS,
        SELF_COLLISION_PUSHOUTS, SIX_DOF_EFFECTORS_SOLVED, SIX_DOF_WRIST_CLAMPED_TOTAL,
        TOTAL_UPDATE_CALLS, WRITE_ENABLED,
    };
    use crate::{build_abs_jmp_detour, detour, seh};

    static INSTALLED: AtomicBool = AtomicBool::new(false);
    static PRE_EXPR_INSTALLED: AtomicBool = AtomicBool::new(false);
    static UPDATE_VA: AtomicU64 = AtomicU64::new(0);
    static HANDLE_TO_ENTITY_VA: AtomicU64 = AtomicU64::new(0);
    static ORIG_TRAMPOLINE_VA: AtomicU64 = AtomicU64::new(0);
    static ORIG_FAST_POSE_TRAMPOLINE_VA: AtomicU64 = AtomicU64::new(0);
    static ORIG_EXPRS_TASK_TRAMPOLINE_VA: AtomicU64 = AtomicU64::new(0);
    static ORIG_EXPR_TASK_TRAMPOLINE_VA: AtomicU64 = AtomicU64::new(0);
    static IN_FLIGHT_DETOUR_CALLS: AtomicU32 = AtomicU32::new(0);
    static SKEL_TRANSFORMS_OFF: AtomicUsize = AtomicUsize::new(0);
    static SKEL_PARENT_MATRIX_OFF: AtomicUsize = AtomicUsize::new(0x08);
    static SKEL_TOTAL_BONES_OFF: AtomicUsize = AtomicUsize::new(0x108);
    static ACTIVE_QUEUE: OnceLock<RwLock<Option<Arc<CrSkeletonWriteQueue>>>> = OnceLock::new();

    // Lock-free Spike 0.2 `crFrame` DOF census watch state (covers bone indices `0..1280`,
    // unioned across all `crmtNodeExpression(s)::Task` invocations per frame on the watched rig).
    static CENSUS_WATCH_SKEL_PTR: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_CAPTURED_SKEL_PTR: AtomicUsize = AtomicUsize::new(0);
    static CENSUS_SAMPLES: AtomicU64 = AtomicU64::new(0);
    static CENSUS_FRAME_SIZE: AtomicU32 = AtomicU32::new(0);
    static CENSUS_NUM_DOFS: AtomicU32 = AtomicU32::new(0);
    static CENSUS_HAS_POSE_ENTRIES: AtomicBool = AtomicBool::new(false);
    static CENSUS_MOVER_MASK: AtomicU32 = AtomicU32::new(0);
    static CENSUS_ROT_MASK: [AtomicU64; 20] = [const { AtomicU64::new(0) }; 20];
    static CENSUS_TRANS_MASK: [AtomicU64; 20] = [const { AtomicU64::new(0) }; 20];

    pub fn set_cr_frame_census_watch(skeleton_ptr: usize) {
        let prev = CENSUS_WATCH_SKEL_PTR.swap(skeleton_ptr, Ordering::AcqRel);
        if prev != skeleton_ptr {
            CENSUS_SAMPLES.store(0, Ordering::Release);
            CENSUS_CAPTURED_SKEL_PTR.store(0, Ordering::Release);
            CENSUS_FRAME_SIZE.store(0, Ordering::Relaxed);
            CENSUS_NUM_DOFS.store(0, Ordering::Relaxed);
            CENSUS_HAS_POSE_ENTRIES.store(false, Ordering::Relaxed);
            CENSUS_MOVER_MASK.store(0, Ordering::Relaxed);
            for slot in &CENSUS_ROT_MASK {
                slot.store(0, Ordering::Relaxed);
            }
            for slot in &CENSUS_TRANS_MASK {
                slot.store(0, Ordering::Relaxed);
            }
        }
    }

    pub fn read_cr_frame_census(skeleton_ptr: usize) -> Option<super::RawCrFrameDofCensus> {
        if skeleton_ptr == 0 {
            return None;
        }
        let samples = CENSUS_SAMPLES.load(Ordering::Acquire);
        let captured_ptr = CENSUS_CAPTURED_SKEL_PTR.load(Ordering::Acquire);
        if samples == 0 || captured_ptr != skeleton_ptr {
            return None;
        }
        let mut rot_writable_mask = [0u64; 20];
        let mut trans_writable_mask = [0u64; 20];
        for i in 0..20 {
            rot_writable_mask[i] = CENSUS_ROT_MASK[i].load(Ordering::Relaxed);
            trans_writable_mask[i] = CENSUS_TRANS_MASK[i].load(Ordering::Relaxed);
        }
        let mover_mask = CENSUS_MOVER_MASK.load(Ordering::Relaxed);
        Some(super::RawCrFrameDofCensus {
            skeleton_ptr: captured_ptr,
            frame_size: CENSUS_FRAME_SIZE.load(Ordering::Relaxed),
            num_dofs: CENSUS_NUM_DOFS.load(Ordering::Relaxed),
            has_pose_entries: CENSUS_HAS_POSE_ENTRIES.load(Ordering::Relaxed),
            samples,
            mover_trans_writable: (mover_mask & 1) != 0,
            mover_rot_writable: (mover_mask & 2) != 0,
            rot_writable_mask,
            trans_writable_mask,
        })
    }

    // Wait-free atomic snapshot of the active verified `CrFrameLayoutSpec` for worker threads.
    static CF_VERIFIED: AtomicBool = AtomicBool::new(false);
    static CF_EXPRS_BUF_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_EXPRS_CREATURE_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_EXPRS_FRAMEDATA_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_EXPRS_POSE_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_EXPR_BUF_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_EXPR_CREATURE_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_EXPR_FRAMEDATA_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_EXPR_POSE_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_CREATURE_SKEL_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_FD_DOFS_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_FD_NUM_DOFS_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_FD_FRAME_SIZE_OFF: AtomicUsize = AtomicUsize::new(0);
    static CF_DOF_STRIDE: AtomicUsize = AtomicUsize::new(0);
    static CF_POSE_STRIDE: AtomicUsize = AtomicUsize::new(0);
    static CF_TRACK_BONE_TRANS: AtomicU8 = AtomicU8::new(0);
    static CF_TRACK_BONE_ROT: AtomicU8 = AtomicU8::new(1);
    static CF_TRACK_BONE_SCALE: AtomicU8 = AtomicU8::new(2);
    static CF_TRACK_MOVER_TRANS: AtomicU8 = AtomicU8::new(5);
    static CF_TRACK_MOVER_ROT: AtomicU8 = AtomicU8::new(6);

    fn store_cr_frame_layout(spec: &CrFrameLayoutSpec) {
        CF_EXPRS_BUF_OFF.store(spec.exprs_task_buffer_offset, Ordering::Relaxed);
        CF_EXPRS_CREATURE_OFF.store(spec.exprs_task_creature_offset, Ordering::Relaxed);
        CF_EXPRS_FRAMEDATA_OFF.store(spec.exprs_task_framedata_offset, Ordering::Relaxed);
        CF_EXPRS_POSE_OFF.store(spec.exprs_task_pose_entries_offset, Ordering::Relaxed);
        CF_EXPR_BUF_OFF.store(spec.expr_task_buffer_offset, Ordering::Relaxed);
        CF_EXPR_CREATURE_OFF.store(spec.expr_task_creature_offset, Ordering::Relaxed);
        CF_EXPR_FRAMEDATA_OFF.store(spec.expr_task_framedata_offset, Ordering::Relaxed);
        CF_EXPR_POSE_OFF.store(spec.expr_task_pose_entries_offset, Ordering::Relaxed);
        CF_CREATURE_SKEL_OFF.store(spec.creature_skeleton_offset, Ordering::Relaxed);
        CF_FD_DOFS_OFF.store(spec.framedata_dofs_offset, Ordering::Relaxed);
        CF_FD_NUM_DOFS_OFF.store(spec.framedata_num_dofs_offset, Ordering::Relaxed);
        CF_FD_FRAME_SIZE_OFF.store(spec.framedata_frame_size_offset, Ordering::Relaxed);
        CF_DOF_STRIDE.store(spec.dof_stride, Ordering::Relaxed);
        CF_POSE_STRIDE.store(spec.pose_entry_stride, Ordering::Relaxed);
        CF_TRACK_BONE_TRANS.store(spec.track_bone_translation, Ordering::Relaxed);
        CF_TRACK_BONE_ROT.store(spec.track_bone_rotation, Ordering::Relaxed);
        CF_TRACK_BONE_SCALE.store(spec.track_bone_scale, Ordering::Relaxed);
        CF_TRACK_MOVER_TRANS.store(spec.track_mover_translation, Ordering::Relaxed);
        CF_TRACK_MOVER_ROT.store(spec.track_mover_rotation, Ordering::Relaxed);
        CF_VERIFIED.store(spec.is_verified(), Ordering::Release);
    }

    #[inline]
    fn load_cr_frame_layout() -> CrFrameLayoutSpec {
        if !CF_VERIFIED.load(Ordering::Acquire) {
            return CrFrameLayoutSpec::gta6_rage9_unverified();
        }
        CrFrameLayoutSpec {
            exprs_task_buffer_offset: CF_EXPRS_BUF_OFF.load(Ordering::Relaxed),
            exprs_task_creature_offset: CF_EXPRS_CREATURE_OFF.load(Ordering::Relaxed),
            exprs_task_framedata_offset: CF_EXPRS_FRAMEDATA_OFF.load(Ordering::Relaxed),
            exprs_task_pose_entries_offset: CF_EXPRS_POSE_OFF.load(Ordering::Relaxed),
            expr_task_buffer_offset: CF_EXPR_BUF_OFF.load(Ordering::Relaxed),
            expr_task_creature_offset: CF_EXPR_CREATURE_OFF.load(Ordering::Relaxed),
            expr_task_framedata_offset: CF_EXPR_FRAMEDATA_OFF.load(Ordering::Relaxed),
            expr_task_pose_entries_offset: CF_EXPR_POSE_OFF.load(Ordering::Relaxed),
            creature_skeleton_offset: CF_CREATURE_SKEL_OFF.load(Ordering::Relaxed),
            framedata_dofs_offset: CF_FD_DOFS_OFF.load(Ordering::Relaxed),
            framedata_num_dofs_offset: CF_FD_NUM_DOFS_OFF.load(Ordering::Relaxed),
            framedata_frame_size_offset: CF_FD_FRAME_SIZE_OFF.load(Ordering::Relaxed),
            dof_stride: CF_DOF_STRIDE.load(Ordering::Relaxed),
            dof_offset_field: 0x00,
            dof_id_field: 0x02,
            dof_track_field: 0x04,
            dof_type_field: 0x05,
            pose_entry_stride: CF_POSE_STRIDE.load(Ordering::Relaxed),
            pose_entry_trans_read_offset: 0x00,
            pose_entry_rot_read_offset: 0x02,
            pose_entry_scale_read_offset: 0x04,
            pose_entry_trans_write_offset: 0x06,
            pose_entry_rot_write_offset: 0x08,
            pose_entry_scale_write_offset: 0x0A,
            track_bone_translation: CF_TRACK_BONE_TRANS.load(Ordering::Relaxed),
            track_bone_rotation: CF_TRACK_BONE_ROT.load(Ordering::Relaxed),
            track_bone_scale: CF_TRACK_BONE_SCALE.load(Ordering::Relaxed),
            track_mover_translation: CF_TRACK_MOVER_TRANS.load(Ordering::Relaxed),
            track_mover_rotation: CF_TRACK_MOVER_ROT.load(Ordering::Relaxed),
        }
    }

    #[inline]
    fn is_plausible_user_ptr(p: usize) -> bool {
        (0x0001_0000..=0x0000_7FFF_FFFF_FFFF).contains(&p)
    }

    /// Read a bounded NUL-terminated ASCII `crBoneData::m_Name` string (`<= 96` bytes) inside a
    /// zero-`Drop` inner SEH guard so a malformed or unmapped name pointer on one sub-skeleton
    /// safely degrades to an empty string without faulting the skeleton capture.
    unsafe fn read_bone_name_bounded_seh(name_ptr: usize) -> String {
        if !is_plausible_user_ptr(name_ptr) {
            return String::new();
        }
        let raw = seh::try_seh(|| {
            let mut buf = [0u8; 96];
            let mut len = 0usize;
            while len < buf.len() {
                let b = *((name_ptr + len) as *const u8);
                if b == 0 {
                    break;
                }
                if !(0x20..=0x7E).contains(&b) {
                    return ([0u8; 96], 0usize);
                }
                buf[len] = b;
                len += 1;
            }
            (buf, len)
        });
        match raw {
            Ok((buf, len)) if len > 0 => {
                String::from_utf8_lossy(&buf[..len]).into_owned()
            }
            _ => String::new(),
        }
    }

    pub fn set_write_enabled(enabled: bool) {
        WRITE_ENABLED.store(enabled, Ordering::Release);
    }

    pub fn stats() -> CrSkeletonHookStats {
        CrSkeletonHookStats {
            installed: INSTALLED.load(Ordering::Acquire),
            pre_expr_installed: PRE_EXPR_INSTALLED.load(Ordering::Acquire),
            write_enabled: WRITE_ENABLED.load(Ordering::Acquire),
            update_va: UPDATE_VA.load(Ordering::Acquire),
            handle_to_entity_va: HANDLE_TO_ENTITY_VA.load(Ordering::Acquire),
            total_update_calls: TOTAL_UPDATE_CALLS.load(Ordering::Relaxed),
            matched_update_calls: MATCHED_UPDATE_CALLS.load(Ordering::Relaxed),
            bones_written_total: BONES_WRITTEN_TOTAL.load(Ordering::Relaxed),
            post_facial_bones_written: POST_FACIAL_BONES_WRITTEN.load(Ordering::Relaxed),
            pre_expr_calls: PRE_EXPR_CALLS.load(Ordering::Relaxed),
            pre_expr_dofs_written: PRE_EXPR_DOFS_WRITTEN.load(Ordering::Relaxed),
            self_collision_pushouts: SELF_COLLISION_PUSHOUTS.load(Ordering::Relaxed),
            ik_pins_solved_total: IK_PINS_SOLVED_TOTAL.load(Ordering::Relaxed),
            six_dof_effectors_solved: SIX_DOF_EFFECTORS_SOLVED.load(Ordering::Relaxed),
            six_dof_wrist_clamped_count: SIX_DOF_WRIST_CLAMPED_TOTAL.load(Ordering::Relaxed),
            max_elbow_twist_deg: MAX_ELBOW_TWIST_MILLIDEG.load(Ordering::Relaxed) as f32 / 1000.0,
            seh_faults: SEH_FAULTS.load(Ordering::Relaxed),
        }
    }

    /// Decode RDR2's 32m×32m sector-packed `Mat34V` world translation (verified at `0x02644cc1..0x02644d08`).
    /// `pos[3]` packs two signed `i16` sector indices (`tile_x` in low 16 bits, `tile_y` in high 16 bits)
    /// multiplied by `32.0` meters and added to `pos[0..2]`.
    #[inline]
    unsafe fn read_parent_matrix(ptr: usize) -> Option<RageMat34V> {
        if !is_plausible_user_ptr(ptr) {
            return None;
        }
        let mut mat = core::ptr::read_unaligned(ptr as *const RageMat34V);
        if mat.right[..3].iter().all(|v| v.is_finite())
            && mat.forward[..3].iter().all(|v| v.is_finite())
            && mat.up[..3].iter().all(|v| v.is_finite())
            && mat.pos[..3].iter().all(|v| v.is_finite())
        {
            let w_bits = mat.pos[3].to_bits();
            // RAGE packs sector coords when `pos[3]` is not 1.0f (`0x3F80_0000`) and non-zero.
            if w_bits != 0 && w_bits != 0x3F80_0000 {
                let tile_x = (w_bits & 0xFFFF) as i16;
                let tile_y = ((w_bits >> 16) & 0xFFFF) as i16;
                if tile_x.abs() < 1024 && tile_y.abs() < 1024 {
                    mat.pos[0] += f32::from(tile_x) * 32.0;
                    mat.pos[1] += f32::from(tile_y) * 32.0;
                }
            }
            Some(mat)
        } else {
            None
        }
    }

    pub fn read_live_entity_skeleton_win32(
        handle_to_entity_va: u64,
        entity_id: i32,
        layout: &SkeletonLayoutSpec,
    ) -> Result<LiveEntitySkeletonSnapshot, String> {
        if handle_to_entity_va == 0 {
            return Err("handle_to_entity_va is 0".into());
        }
        if entity_id == 0 {
            return Err("entity_id is 0".into());
        }
        if !layout.is_verified() {
            return Err("SkeletonLayoutSpec is not verified".into());
        }

        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            seh::try_seh(|| unsafe {
                let handle_to_entity: unsafe extern "C" fn(i32) -> *mut c_void =
                    core::mem::transmute::<usize, unsafe extern "C" fn(i32) -> *mut c_void>(
                        handle_to_entity_va as usize,
                    );
                let entity_ptr = handle_to_entity(entity_id) as usize;
                if !is_plausible_user_ptr(entity_ptr) {
                    return Err(format!(
                        "handle_to_entity({entity_id}) returned null/invalid 0x{entity_ptr:x}"
                    ));
                }

                // Resolve crSkeleton* via virtual GetFragInst() or fallback fwDynamicEntityComponent.
                let mut skel_ptr = 0usize;
                let vtable = *(entity_ptr as *const usize);
                if is_plausible_user_ptr(vtable) {
                    let get_frag_fn_va =
                        *((vtable + layout.frag_inst_vtable_offset) as *const usize);
                    if is_plausible_user_ptr(get_frag_fn_va) {
                        let get_frag: unsafe extern "C" fn(*mut c_void) -> *mut c_void =
                            core::mem::transmute::<
                                usize,
                                unsafe extern "C" fn(*mut c_void) -> *mut c_void,
                            >(get_frag_fn_va);
                        let frag_inst = get_frag(entity_ptr as *mut c_void) as usize;
                        if is_plausible_user_ptr(frag_inst) {
                            let cache_entry =
                                *((frag_inst + layout.frag_cache_offset) as *const usize);
                            if is_plausible_user_ptr(cache_entry) {
                                skel_ptr = *((cache_entry + layout.frag_cache_skeleton_offset)
                                    as *const usize);
                            }
                        }
                    }
                }
                if !is_plausible_user_ptr(skel_ptr) {
                    let dyn_comp = *((entity_ptr + layout.entity_dyn_comp_offset) as *const usize);
                    if is_plausible_user_ptr(dyn_comp) {
                        skel_ptr =
                            *((dyn_comp + layout.dyn_comp_skeleton_offset) as *const usize);
                    }
                }
                if !is_plausible_user_ptr(skel_ptr) {
                    return Err(format!(
                        "entity {entity_id} (0x{entity_ptr:x}) has null crSkeleton*"
                    ));
                }

                let transforms_ptr =
                    *((skel_ptr + layout.skel_transforms_offset) as *const usize);
                let parent_matrix_ptr =
                    *((skel_ptr + layout.skel_parent_matrix_offset) as *const usize);
                let num_sub_skeletons =
                    *((skel_ptr + layout.skel_num_datas_offset) as *const u32);
                let total_bones = *((skel_ptr + layout.skel_total_bones_offset) as *const u32);
                let skel_scale = *((skel_ptr + layout.skel_scale_offset) as *const f32);

                if !is_plausible_user_ptr(transforms_ptr) {
                    return Err(format!(
                        "crSkeleton 0x{skel_ptr:x} has null m_Transforms"
                    ));
                }
                if total_bones == 0 || total_bones > 2048 {
                    return Err(format!(
                        "crSkeleton 0x{skel_ptr:x} implausible total_bones={total_bones}"
                    ));
                }
                if num_sub_skeletons == 0 || (num_sub_skeletons as usize) > layout.skel_max_datas {
                    return Err(format!(
                        "crSkeleton 0x{skel_ptr:x} implausible num_sub_skeletons={num_sub_skeletons}"
                    ));
                }

                let parent_matrix = read_parent_matrix(parent_matrix_ptr);

                // Walk composite sub-skeletons to collect bone_id, parent_index, and default rest poses.
                let mut rest_bones = Vec::with_capacity(total_bones as usize);
                let mut sub_spans: Vec<(usize, usize, Option<u16>)> =
                    Vec::with_capacity(num_sub_skeletons as usize);
                let mut sub_skeleton_attachments: Vec<(u32, u16, u16)> =
                    Vec::with_capacity(num_sub_skeletons as usize);

                for sub_i in 0..(num_sub_skeletons as usize) {
                    let skel_data_ptr =
                        *((skel_ptr + layout.skel_datas_array_offset + sub_i * 8) as *const usize);
                    if !is_plausible_user_ptr(skel_data_ptr) {
                        break;
                    }
                    let sub_bones =
                        *((skel_data_ptr + layout.skel_data_num_bones_offset) as *const u16)
                            as usize;
                    let bones_arr =
                        *((skel_data_ptr + layout.skel_data_bones_offset) as *const usize);
                    let parents_arr =
                        *((skel_data_ptr + layout.skel_data_parent_indices_offset) as *const usize);
                    if sub_bones == 0
                        || rest_bones.len() + sub_bones > total_bones as usize
                        || !is_plausible_user_ptr(bones_arr)
                    {
                        break;
                    }

                    let attach_bone = if sub_i > 0 {
                        Some(
                            *((skel_ptr + layout.skel_attach_indices_offset + sub_i * 2)
                                as *const u16),
                        )
                    } else {
                        None
                    };
                    sub_skeleton_attachments.push((
                        sub_i as u32,
                        sub_bones as u16,
                        attach_bone.unwrap_or(0),
                    ));
                    let base_idx = rest_bones.len();
                    sub_spans.push((base_idx, sub_bones, attach_bone));

                    for local_i in 0..sub_bones {
                        let bone_ptr = bones_arr + local_i * layout.bone_data_stride;
                        let def_rot = core::ptr::read_unaligned(
                            (bone_ptr + layout.bone_data_default_rot_offset) as *const [f32; 4],
                        );
                        let def_pos4 = core::ptr::read_unaligned(
                            (bone_ptr + layout.bone_data_default_pos_offset) as *const [f32; 4],
                        );
                        let engine_bone_id = core::ptr::read_unaligned(
                            (bone_ptr + layout.bone_data_id_offset) as *const u16,
                        );
                        let name = if layout.bone_data_name_offset != 0 {
                            let name_ptr = core::ptr::read_unaligned(
                                (bone_ptr + layout.bone_data_name_offset) as *const usize,
                            );
                            read_bone_name_bounded_seh(name_ptr)
                        } else {
                            String::new()
                        };
                        let parent_index = if is_plausible_user_ptr(parents_arr) {
                            *((parents_arr + local_i * 2) as *const i16)
                        } else {
                            -1
                        };
                        rest_bones.push(LiveRestBone {
                            bone_index: (base_idx + local_i) as u16,
                            engine_bone_id,
                            parent_index,
                            name,
                            default_rot: def_rot,
                            default_pos: [def_pos4[0], def_pos4[1], def_pos4[2]],
                            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                            retarget_rest_local_rot: def_rot,
                            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
                        });
                    }
                }

                compute_live_rest_object_rotations(&mut rest_bones, &sub_spans);

                // Read current local transforms (`m_Transforms[0..N]`) and object-space positions
                // (`m_Transforms[N..2N]`) for full X-ray diagnostic visibility.
                let mut local_rotations = Vec::with_capacity(rest_bones.len());
                let mut local_positions = Vec::with_capacity(rest_bones.len());
                for i in 0..rest_bones.len() {
                    let tf = core::ptr::read_unaligned(
                        (transforms_ptr + i * core::mem::size_of::<RageTransformV>())
                            as *const RageTransformV,
                    );
                    local_rotations.push(tf.rotation);
                    local_positions.push([tf.translation[0], tf.translation[1], tf.translation[2]]);
                }
                let obj_base = transforms_ptr
                    + (total_bones as usize) * core::mem::size_of::<RageTransformV>();
                let mut object_positions = Vec::with_capacity(rest_bones.len());
                for i in 0..rest_bones.len() {
                    let tf = core::ptr::read_unaligned(
                        (obj_base + i * core::mem::size_of::<RageTransformV>())
                            as *const RageTransformV,
                    );
                    object_positions.push([tf.translation[0], tf.translation[1], tf.translation[2]]);
                }

                Ok(LiveEntitySkeletonSnapshot {
                    entity_id,
                    entity_ptr,
                    cr_skeleton_ptr: skel_ptr,
                    transforms_ptr,
                    parent_matrix_ptr,
                    num_sub_skeletons,
                    total_bones,
                    skel_scale: if skel_scale.is_finite() && skel_scale > 0.0 {
                        skel_scale
                    } else {
                        1.0
                    },
                    parent_matrix,
                    sub_skeleton_attachments,
                    rest_bones,
                    local_rotations,
                    local_positions,
                    object_positions,
                })
            })
        }));

        match res {
            Ok(Ok(Ok(snap))) => Ok(snap),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(fault)) => Err(format!("SEH fault inspecting skeleton: {fault:?}")),
            Err(_) => Err("panic caught inspecting live skeleton".into()),
        }
    }

    pub(super) fn live_owner(va: u64, ped: i32) -> Option<u64> {
        if va == 0 || ped == 0 {
            return None;
        }
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            seh::try_seh(|| unsafe { resolve_owner(va, ped) })
        }));
        res.ok().and_then(Result::ok).flatten().map(|p| p as u64)
    }

    // Call only from within the SEH guard on the script fiber.
    unsafe fn resolve_owner(handle_to_entity_va: u64, entity_id: i32) -> Option<usize> {
        let handle_to_entity: unsafe extern "C" fn(i32) -> *mut c_void =
            core::mem::transmute::<usize, unsafe extern "C" fn(i32) -> *mut c_void>(
                handle_to_entity_va as usize,
            );
        let entity_ptr = handle_to_entity(entity_id) as usize;
        if !is_plausible_user_ptr(entity_ptr) {
            return None;
        }
        Some(entity_ptr)
    }

    // Call only from within the SEH guard on the script fiber.
    unsafe fn resolve_live_skeleton(
        handle_to_entity_va: u64,
        entity_id: i32,
        layout: &SkeletonLayoutSpec,
    ) -> Option<(usize, usize)> {
        let entity_ptr = resolve_owner(handle_to_entity_va, entity_id)?;
        let mut skel_ptr = 0usize;
        let vtable = *(entity_ptr as *const usize);
        if is_plausible_user_ptr(vtable) {
            let get_frag_fn_va =
                *((vtable + layout.frag_inst_vtable_offset) as *const usize);
            if is_plausible_user_ptr(get_frag_fn_va) {
                let get_frag: unsafe extern "C" fn(*mut c_void) -> *mut c_void =
                    core::mem::transmute::<
                        usize,
                        unsafe extern "C" fn(*mut c_void) -> *mut c_void,
                    >(get_frag_fn_va);
                let frag_inst = get_frag(entity_ptr as *mut c_void) as usize;
                if is_plausible_user_ptr(frag_inst) {
                    let cache_entry =
                        *((frag_inst + layout.frag_cache_offset) as *const usize);
                    if is_plausible_user_ptr(cache_entry) {
                        skel_ptr = *((cache_entry + layout.frag_cache_skeleton_offset)
                            as *const usize);
                    }
                }
            }
        }
        if !is_plausible_user_ptr(skel_ptr) {
            let dyn_comp = *((entity_ptr + layout.entity_dyn_comp_offset) as *const usize);
            if is_plausible_user_ptr(dyn_comp) {
                skel_ptr =
                    *((dyn_comp + layout.dyn_comp_skeleton_offset) as *const usize);
            }
        }
        if !is_plausible_user_ptr(skel_ptr) {
            return None;
        }
        Some((entity_ptr, skel_ptr))
    }

    pub(super) fn live_identity(
        handle_to_entity_va: u64,
        entity_id: i32,
        layout: &SkeletonLayoutSpec,
    ) -> Option<super::SkeletonIdentity> {
        if handle_to_entity_va == 0 || entity_id == 0 || !layout.is_verified() {
            return None;
        }
        // Same FNV-1a order as build_cached_live_skeleton_from_snapshot, with no strings,
        // collections or destructors crossing SEH. Reject any incomplete composite.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            seh::try_seh(|| unsafe {
                let (entity, skel) = resolve_live_skeleton(handle_to_entity_va, entity_id, layout)?;
                let total = *((skel + layout.skel_total_bones_offset) as *const u32);
                let subs = *((skel + layout.skel_num_datas_offset) as *const u32) as usize;
                let transforms = *((skel + layout.skel_transforms_offset) as *const usize);
                if !(1..=2048).contains(&total) || !(1..=layout.skel_max_datas).contains(&subs)
                    || !is_plausible_user_ptr(transforms)
                {
                    return None;
                }
                let mut sig = 0xcbf2_9ce4_8422_2325u64;
                let mut feed = |byte: u8| {
                    sig = (sig ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
                };
                total.to_le_bytes().into_iter().for_each(&mut feed);
                let mut seen = 0;
                for i in 0..subs {
                    let data = *((skel + layout.skel_datas_array_offset + i * 8) as *const usize);
                    if !is_plausible_user_ptr(data) {
                        return None;
                    }
                    let count = *((data + layout.skel_data_num_bones_offset) as *const u16) as usize;
                    let bones = *((data + layout.skel_data_bones_offset) as *const usize);
                    seen += count;
                    if count == 0 || seen > total as usize || !is_plausible_user_ptr(bones) {
                        return None;
                    }
                    for j in 0..count {
                        let bone = bones + j * layout.bone_data_stride;
                        let id = core::ptr::read_unaligned((bone + layout.bone_data_id_offset) as *const u16);
                        id.to_le_bytes().into_iter().for_each(&mut feed);
                        if layout.bone_data_name_offset != 0 {
                            let name = core::ptr::read_unaligned((bone + layout.bone_data_name_offset) as *const usize);
                            if !is_plausible_user_ptr(name) {
                                continue;
                            }
                            for k in 0..96 {
                                let ch = *((name + k) as *const u8);
                                if ch == 0 {
                                    break;
                                }
                                if !(0x20..=0x7e).contains(&ch) {
                                    return None;
                                }
                                feed(ch);
                            }
                        }
                    }
                }
                (seen == total as usize).then_some(super::SkeletonIdentity {
                    entity: entity as u64,
                    skeleton: skel,
                    transforms,
                    count: total,
                    signature: sig,
                })
            })
        }));
        res.ok().and_then(Result::ok).flatten()
    }

    pub fn sample_live_world_bones_fast_win32(
        handle_to_entity_va: u64,
        entity_id: i32,
        layout: &SkeletonLayoutSpec,
        canonical_to_live_idx: &[(u16, u16, [f32; 4])],
    ) -> Option<Vec<(u16, TransformPod)>> {
        if handle_to_entity_va == 0
            || entity_id == 0
            || !layout.is_verified()
            || canonical_to_live_idx.is_empty()
        {
            return None;
        }
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            seh::try_seh(|| unsafe {
                let (_, skel_ptr) = resolve_live_skeleton(handle_to_entity_va, entity_id, layout)?;
                let transforms_ptr =
                    *((skel_ptr + layout.skel_transforms_offset) as *const usize);
                let parent_matrix_ptr =
                    *((skel_ptr + layout.skel_parent_matrix_offset) as *const usize);
                let total_bones = *((skel_ptr + layout.skel_total_bones_offset) as *const u32);
                if !is_plausible_user_ptr(transforms_ptr)
                    || total_bones == 0
                    || total_bones > 2048
                {
                    return None;
                }
                let pm = read_parent_matrix(parent_matrix_ptr)?;
                let pm_q = pm.to_bone_matrix_3x4().to_transform_pod().rotation_quat();
                // Backlot canonical space faces -Y while RAGE character object space faces +Y.
                let canon_root_q = (pm_q * glam::Quat::from_rotation_z(core::f32::consts::PI)).normalize();
                let obj_base = transforms_ptr
                    + (total_bones as usize) * core::mem::size_of::<RageTransformV>();

                let mut out = Vec::with_capacity(canonical_to_live_idx.len());
                for &(canon_id, live_idx, live_rest_obj_arr) in canonical_to_live_idx {
                    if u32::from(live_idx) >= total_bones {
                        continue;
                    }
                    let tf = core::ptr::read_unaligned(
                        (obj_base + (live_idx as usize) * core::mem::size_of::<RageTransformV>())
                            as *const RageTransformV,
                    );
                    let ox = tf.translation[0];
                    let oy = tf.translation[1];
                    let oz = tf.translation[2];
                    let wx = pm.right[0] * ox + pm.forward[0] * oy + pm.up[0] * oz + pm.pos[0];
                    let wy = pm.right[1] * ox + pm.forward[1] * oy + pm.up[1] * oz + pm.pos[1];
                    let wz = pm.right[2] * ox + pm.forward[2] * oy + pm.up[2] * oz + pm.pos[2];
                    if wx.is_finite() && wy.is_finite() && wz.is_finite() {
                        let Some(rotation) = super::sampled_object_rotation(tf.rotation) else {
                            continue;
                        };
                        let wq = super::live_object_rot_to_canonical_world_rot(
                            rotation,
                            live_rest_obj_arr,
                            canon_root_q,
                        );
                        out.push((
                            canon_id,
                            TransformPod::from_glam(glam::Vec3::new(wx, wy, wz), wq),
                        ));
                    }
                }
                if out.is_empty() {
                    None
                } else {
                    Some(out)
                }
            })
        }));
        res.ok().and_then(Result::ok).flatten()
    }

    #[inline]
    unsafe fn apply_pre_expression_for_task(task: *mut c_void, is_plural_expressions: bool) {
        if task.is_null() {
            return;
        }
        let layout = load_cr_frame_layout();
        if !layout.is_verified() {
            return;
        }
        let task_addr = task as usize;
        let (buf_off, creature_off, fd_off, pose_off) = if is_plural_expressions {
            (
                layout.exprs_task_buffer_offset,
                layout.exprs_task_creature_offset,
                layout.exprs_task_framedata_offset,
                layout.exprs_task_pose_entries_offset,
            )
        } else {
            (
                layout.expr_task_buffer_offset,
                layout.expr_task_creature_offset,
                layout.expr_task_framedata_offset,
                layout.expr_task_pose_entries_offset,
            )
        };

        // Resolve `crSkeleton*` via a zero-`Drop` SEH probe before pinning an SPMC slot so
        // non-target NPCs/horses exit in ~2 ns via `might_match_skeleton_ptr`.
        let skel_probe = seh::try_seh(|| {
            let creature_ptr = *((task_addr + creature_off) as *const usize);
            if !is_plausible_user_ptr(creature_ptr) {
                return 0usize;
            }
            let skel_ptr = *((creature_ptr + layout.creature_skeleton_offset) as *const usize);
            if is_plausible_user_ptr(skel_ptr) {
                skel_ptr
            } else {
                0usize
            }
        });
        let skel_addr = match skel_probe {
            Ok(p) if p != 0 => p,
            Ok(_) => return,
            Err(_) => {
                SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                return;
            }
        };

        if let Some(cell) = ACTIVE_QUEUE.get() {
            if let Ok(guard) = cell.try_read() {
                if let Some(queue) = guard.as_ref() {
                    if queue.might_match_skeleton_ptr(skel_addr) {
                        // Pin SPMC reader strictly OUTSIDE `seh::try_seh` (zero `Drop` inside SEH).
                        let snapshot = queue.acquire_snapshot();
                        let run_res =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                seh::try_seh(|| {
                                    let total_bones = *((skel_addr
                                        + SKEL_TOTAL_BONES_OFF.load(Ordering::Relaxed))
                                        as *const u32);
                                    let buf_ptr = *((task_addr + buf_off) as *const usize);
                                    let fd_ptr = *((task_addr + fd_off) as *const usize);
                                    let pose_ptr = *((task_addr + pose_off) as *const usize);
                                    if total_bones == 0
                                        || total_bones > 2048
                                        || !is_plausible_user_ptr(buf_ptr)
                                        || !is_plausible_user_ptr(fd_ptr)
                                    {
                                        return (false, 0usize);
                                    }
                                    let frame_size =
                                        *((fd_ptr + layout.framedata_frame_size_offset)
                                            as *const u16) as usize;
                                    if frame_size <= CR_FRAME_SENTINEL_RESERVE_BYTES {
                                        return (false, 0usize);
                                    }
                                    let num_dofs = *((fd_ptr + layout.framedata_num_dofs_offset)
                                        as *const u32)
                                        as usize;
                                    let dofs_ptr =
                                        *((fd_ptr + layout.framedata_dofs_offset) as *const usize);

                                    let frame_buf =
                                        core::slice::from_raw_parts_mut(buf_ptr as *mut u8, frame_size);
                                    let pose_entries = if is_plausible_user_ptr(pose_ptr) {
                                        Some(core::slice::from_raw_parts(
                                            pose_ptr as *const u8,
                                            (total_bones as usize) * layout.pose_entry_stride,
                                        ))
                                    } else {
                                        None
                                    };
                                    let dofs_bytes = if num_dofs > 0
                                        && num_dofs <= 4096
                                        && is_plausible_user_ptr(dofs_ptr)
                                    {
                                        Some(core::slice::from_raw_parts(
                                            dofs_ptr as *const u8,
                                            num_dofs * layout.dof_stride,
                                        ))
                                    } else {
                                        None
                                    };

                                    let (matched, res) = snapshot.apply_pre_expression_cr_frame(
                                        skel_addr,
                                        total_bones,
                                        &layout,
                                        frame_buf,
                                        pose_entries,
                                        dofs_bytes,
                                        num_dofs,
                                    );
                                    (matched, res.dofs_written + res.mover_tracks_zeroed)
                                })
                            }));
                        drop(snapshot);

                        match run_res {
                            Ok(Ok((matched, dofs))) => {
                                if matched {
                                    PRE_EXPR_CALLS.fetch_add(1, Ordering::Relaxed);
                                    if dofs > 0 {
                                        PRE_EXPR_DOFS_WRITTEN
                                            .fetch_add(dofs as u64, Ordering::Relaxed);
                                    }
                                }
                            }
                            Ok(Err(_)) | Err(_) => {
                                SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
        }
    }

    #[inline]
    unsafe fn apply_stage2_pre_skin_to_live_skeleton(
        skel: *mut c_void,
        is_fresh_pose: bool,
    ) -> Stage2SkeletonApplyResult {
        let mut out = Stage2SkeletonApplyResult::default();
        if let Some(cell) = ACTIVE_QUEUE.get() {
            if let Ok(guard) = cell.try_read() {
                if let Some(queue) = guard.as_ref() {
                    let skel_addr = skel as usize;
                    if queue.might_match_skeleton_ptr(skel_addr) {
                        // Acquire SPMC reader pin STRICTLY OUTSIDE `seh::try_seh` so an access
                        // violation inside `try_seh` can never skip Rust `Drop` or leak a reader!
                        let snapshot = queue.acquire_snapshot();
                        let run_res =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                seh::try_seh(|| {
                                    // ZERO `Drop` guards inside `try_seh`.
                                    let total_bones = *((skel_addr
                                        + SKEL_TOTAL_BONES_OFF.load(Ordering::Relaxed))
                                        as *const u32);
                                    let transforms_ptr = *((skel_addr
                                        + SKEL_TRANSFORMS_OFF.load(Ordering::Relaxed))
                                        as *const usize);
                                    if total_bones > 0
                                        && total_bones <= 2048
                                        && is_plausible_user_ptr(transforms_ptr)
                                    {
                                        let locals = core::slice::from_raw_parts_mut(
                                            transforms_ptr as *mut RageTransformV,
                                            total_bones as usize,
                                        );
                                        snapshot.apply_stage2_pre_skin_for_transform_v_skeleton(
                                            skel_addr,
                                            total_bones,
                                            is_fresh_pose,
                                            locals,
                                        )
                                    } else {
                                        Stage2SkeletonApplyResult::default()
                                    }
                                })
                            }));
                        drop(snapshot);

                        match run_res {
                            Ok(Ok(res)) => {
                                if res.matched {
                                    MATCHED_UPDATE_CALLS.fetch_add(1, Ordering::Relaxed);
                                    if res.pre_skin_written > 0 {
                                        BONES_WRITTEN_TOTAL.fetch_add(
                                            res.pre_skin_written as u64,
                                            Ordering::Relaxed,
                                        );
                                    }
                                }
                                out = res;
                            }
                            Ok(Err(_)) | Err(_) => {
                                SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
        }
        out
    }

    #[inline]
    unsafe fn record_live_pre_ik_pose(skel: *mut c_void) {
        if let Some(cell) = ACTIVE_QUEUE.get() {
            if let Ok(guard) = cell.try_read() {
                if let Some(queue) = guard.as_ref() {
                    let skel_addr = skel as usize;
                    if queue.might_match_skeleton_ptr(skel_addr) {
                        let snapshot = queue.acquire_snapshot();
                        let run_res =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                seh::try_seh(|| {
                                    let total_bones = *((skel_addr
                                        + SKEL_TOTAL_BONES_OFF.load(Ordering::Relaxed))
                                        as *const u32);
                                    let transforms_ptr = *((skel_addr
                                        + SKEL_TRANSFORMS_OFF.load(Ordering::Relaxed))
                                        as *const usize);
                                    let pm_ptr = *((skel_addr
                                        + SKEL_PARENT_MATRIX_OFF.load(Ordering::Relaxed))
                                        as *const usize);
                                    if total_bones == 0
                                        || total_bones > 2048
                                        || !is_plausible_user_ptr(transforms_ptr)
                                    {
                                        return false;
                                    }
                                    let Some(pm) = read_parent_matrix(pm_ptr) else {
                                        return false;
                                    };
                                    let n = total_bones as usize;
                                    let all = core::slice::from_raw_parts(
                                        transforms_ptr as *const RageTransformV,
                                        n * 2,
                                    );
                                    let (_, objects) = all.split_at(n);
                                    snapshot.record_pre_ik_pose(
                                        skel_addr,
                                        total_bones,
                                        objects,
                                        &pm,
                                    )
                                })
                            }));
                        drop(snapshot);
                        if !matches!(run_res, Ok(Ok(_))) {
                            SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }
        }
    }

    #[inline]
    unsafe fn apply_stage2_post_base_and_facial_to_live_skeleton(
        skel: *mut c_void,
        is_fresh_pose: bool,
    ) -> (usize, usize) {
        if let Some(cell) = ACTIVE_QUEUE.get() {
            if let Ok(guard) = cell.try_read() {
                if let Some(queue) = guard.as_ref() {
                    let skel_addr = skel as usize;
                    if queue.might_match_skeleton_ptr(skel_addr) {
                        let snapshot = queue.acquire_snapshot();
                        let run_res =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                seh::try_seh(|| {
                                    let total_bones = *((skel_addr
                                        + SKEL_TOTAL_BONES_OFF.load(Ordering::Relaxed))
                                        as *const u32);
                                    let transforms_ptr = *((skel_addr
                                        + SKEL_TRANSFORMS_OFF.load(Ordering::Relaxed))
                                        as *const usize);
                                    if total_bones > 0
                                        && total_bones <= 2048
                                        && is_plausible_user_ptr(transforms_ptr)
                                    {
                                        let locals = core::slice::from_raw_parts_mut(
                                            transforms_ptr as *mut RageTransformV,
                                            total_bones as usize,
                                        );
                                        snapshot
                                            .apply_stage2_post_base_and_facial_for_transform_v_skeleton(
                                                skel_addr,
                                                total_bones,
                                                is_fresh_pose,
                                                locals,
                                            )
                                    } else {
                                        (0, 0)
                                    }
                                })
                            }));
                        drop(snapshot);
                        match run_res {
                            Ok(Ok((post_base, post_facial))) => {
                                let tot = post_base + post_facial;
                                if tot > 0 {
                                    BONES_WRITTEN_TOTAL.fetch_add(tot as u64, Ordering::Relaxed);
                                }
                                if post_facial > 0 {
                                    POST_FACIAL_BONES_WRITTEN
                                        .fetch_add(post_facial as u64, Ordering::Relaxed);
                                }
                                return (post_base, post_facial);
                            }
                            Ok(Err(_)) | Err(_) => {
                                SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
        }
        (0, 0)
    }

    #[inline]
    unsafe fn run_live_self_collision(
        skel: *mut c_void,
        spec: &SelfCollisionArmIndices,
    ) -> usize {
        let skel_addr = skel as usize;
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            seh::try_seh(|| {
                let total_bones = *((skel_addr + SKEL_TOTAL_BONES_OFF.load(Ordering::Relaxed))
                    as *const u32);
                let transforms_ptr = *((skel_addr + SKEL_TRANSFORMS_OFF.load(Ordering::Relaxed))
                    as *const usize);
                if total_bones > 0
                    && total_bones <= 2048
                    && is_plausible_user_ptr(transforms_ptr)
                {
                    let n = total_bones as usize;
                    let all = core::slice::from_raw_parts_mut(
                        transforms_ptr as *mut RageTransformV,
                        n * 2,
                    );
                    let (locals, objects) = all.split_at_mut(n);
                    resolve_arm_torso_self_collision(locals, objects, spec)
                } else {
                    0
                }
            })
        }));
        match res {
            Ok(Ok(pushed)) => {
                if pushed > 0 {
                    SELF_COLLISION_PUSHOUTS.fetch_add(pushed as u64, Ordering::Relaxed);
                }
                pushed
            }
            Ok(Err(_)) | Err(_) => {
                SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                0
            }
        }
    }

    #[inline]
    unsafe fn run_live_pelvis_offset_and_ik(
        skel: *mut c_void,
        is_fresh_pose: bool,
        orig_upd: unsafe extern "C" fn(*mut c_void),
    ) {
        let skel_addr = skel as usize;
        // Acquire `ACTIVE_QUEUE` & wait-free SPMC snapshot STRICTLY OUTSIDE `seh::try_seh`
        // (zero `Drop` guards inside SEH!) and drop both before invoking `orig_upd(skel)`.
        let payload = {
            let Some(cell) = ACTIVE_QUEUE.get() else {
                return;
            };
            let Ok(guard) = cell.try_read() else {
                return;
            };
            let Some(queue) = guard.as_ref() else {
                return;
            };
            if !queue.might_match_skeleton_ptr(skel_addr) {
                return;
            }
            let total_bones_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                seh::try_seh(|| {
                    *((skel_addr + SKEL_TOTAL_BONES_OFF.load(Ordering::Relaxed)) as *const u32)
                })
            }));
            let total_bones = match total_bones_res {
                Ok(Ok(tb)) if tb > 0 && tb <= 2048 => tb,
                Ok(Ok(_)) => return,
                Ok(Err(_)) | Err(_) => {
                    SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            };
            let snapshot = queue.acquire_snapshot();
            let extracted =
                snapshot.live_ik_and_pelvis_for_skeleton(skel_addr, total_bones, is_fresh_pose);
            let axial = snapshot.live_axial_effectors_for_skeleton(skel_addr, total_bones);
            drop(snapshot);
            (extracted, axial)
        };

        let (payload, axial_opt) = payload;
        if payload.is_none() && axial_opt.is_none() {
            return;
        }
        let (pins, effectors, pelvis_offset_world, pelvis_idx, pelvis_parent_idx) =
            payload.unwrap_or(([None; 4], [None; 4], None, 0, -1));
        let axial_effectors = axial_opt.unwrap_or([None; 3]);

        let has_pelvis_offset = pelvis_offset_world.is_some_and(|(_, w)| w.is_finite() && w > 1e-4);
        let has_pelvis_axial = axial_effectors.iter().any(|e| {
            e.is_some_and(|ax| {
                ax.is_pelvis
                    && ((ax.position_weight.is_finite() && ax.position_weight > 1e-4)
                        || (ax.orientation_weight.is_finite() && ax.orientation_weight > 1e-4))
            })
        });

        // Pass 1: Live pelvis offset AND any `is_pelvis` axial effector (followed by
        // `orig_upd(skel)` so hip origins in `m_ObjectTransforms` reflect BOTH pelvis translation
        // and pelvis rotation before solving leg/arm IK).
        if has_pelvis_offset || has_pelvis_axial {
            let pel_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                seh::try_seh(|| {
                    let total_bones = *((skel_addr
                        + SKEL_TOTAL_BONES_OFF.load(Ordering::Relaxed))
                        as *const u32);
                    let transforms_ptr = *((skel_addr
                        + SKEL_TRANSFORMS_OFF.load(Ordering::Relaxed))
                        as *const usize);
                    let pm_ptr = *((skel_addr
                        + SKEL_PARENT_MATRIX_OFF.load(Ordering::Relaxed))
                        as *const usize);
                    if total_bones == 0
                        || total_bones > 2048
                        || !is_plausible_user_ptr(transforms_ptr)
                    {
                        return (false, 0usize);
                    }
                    let Some(pm) = read_parent_matrix(pm_ptr) else {
                        return (false, 0usize);
                    };
                    let n = total_bones as usize;
                    let all = core::slice::from_raw_parts_mut(
                        transforms_ptr as *mut RageTransformV,
                        n * 2,
                    );
                    let (locals, objects) = all.split_at_mut(n);
                    let pel_moved = if has_pelvis_offset {
                        apply_live_pelvis_offset(
                            locals,
                            objects,
                            &pm,
                            pelvis_idx,
                            pelvis_parent_idx,
                            pelvis_offset_world,
                        )
                    } else {
                        false
                    };
                    let pel_ax = if has_pelvis_axial {
                        apply_live_pelvis_axial_effectors(locals, objects, &pm, &axial_effectors)
                    } else {
                        0
                    };
                    (pel_moved, pel_ax)
                })
            }));
            match pel_res {
                Ok(Ok((pel_moved, pel_ax))) => {
                    if pel_ax > 0 {
                        SIX_DOF_EFFECTORS_SOLVED.fetch_add(pel_ax as u64, Ordering::Relaxed);
                    }
                    if pel_moved || pel_ax > 0 {
                        orig_upd(skel);
                    }
                }
                Ok(Err(_)) | Err(_) => {
                    SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            }
        }

        // Pass 2: Live analytic 2-bone IK pins + 6-DoF limb & non-pelvis axial effectors (`Head` /
        // `Spine`), followed by a single `orig_upd(skel)` so `SKEL_Pelvis` is never mutated after
        // leg IK pins have solved.
        let has_non_pelvis_axial = axial_effectors.iter().any(|e| {
            e.is_some_and(|ax| {
                !ax.is_pelvis
                    && ((ax.position_weight.is_finite() && ax.position_weight > 1e-4)
                        || (ax.orientation_weight.is_finite() && ax.orientation_weight > 1e-4))
            })
        });
        if pins.iter().any(|p| p.is_some())
            || effectors.iter().any(|e| e.is_some())
            || has_non_pelvis_axial
        {
            let ik_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                seh::try_seh(|| {
                    let total_bones = *((skel_addr
                        + SKEL_TOTAL_BONES_OFF.load(Ordering::Relaxed))
                        as *const u32);
                    let transforms_ptr = *((skel_addr
                        + SKEL_TRANSFORMS_OFF.load(Ordering::Relaxed))
                        as *const usize);
                    let pm_ptr = *((skel_addr
                        + SKEL_PARENT_MATRIX_OFF.load(Ordering::Relaxed))
                        as *const usize);
                    if total_bones == 0
                        || total_bones > 2048
                        || !is_plausible_user_ptr(transforms_ptr)
                    {
                        return (0usize, 0usize, 0usize, [0.0f32; 4]);
                    }
                    let Some(pm) = read_parent_matrix(pm_ptr) else {
                        return (0usize, 0usize, 0usize, [0.0f32; 4]);
                    };
                    let n = total_bones as usize;
                    let all = core::slice::from_raw_parts_mut(
                        transforms_ptr as *mut RageTransformV,
                        n * 2,
                    );
                    let (locals, objects) = all.split_at_mut(n);
                    let mut solved_swivels = [0.0f32; 4];
                    let s_pins = apply_live_two_bone_ik_pins(locals, objects, &pm, &pins);
                    let s_arms = apply_live_six_dof_effectors_with_swivels(
                        locals,
                        objects,
                        &pm,
                        &effectors,
                        &mut solved_swivels,
                    );
                    let s_ax = if has_non_pelvis_axial {
                        apply_live_non_pelvis_axial_effectors(
                            locals,
                            objects,
                            &pm,
                            &axial_effectors,
                        )
                    } else {
                        0
                    };
                    (s_pins, s_arms + s_ax, s_arms, solved_swivels)
                })
            }));
            match ik_res {
                Ok(Ok((s_pins, s_effs, s_arms, solved_swivels))) => {
                    if s_arms > 0 {
                        if let Some(cell) = ACTIVE_QUEUE.get() {
                            if let Ok(guard) = cell.try_read() {
                                if let Some(queue) = guard.as_ref() {
                                    queue.record_six_dof_swivels(skel_addr, &solved_swivels);
                                }
                            }
                        }
                    }
                    if s_pins > 0 {
                        IK_PINS_SOLVED_TOTAL.fetch_add(s_pins as u64, Ordering::Relaxed);
                    }
                    if s_effs > 0 {
                        SIX_DOF_EFFECTORS_SOLVED.fetch_add(s_effs as u64, Ordering::Relaxed);
                    }
                    if s_pins > 0 || s_effs > 0 {
                        orig_upd(skel);
                    }
                }
                Ok(Err(_)) | Err(_) => {
                    SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    #[inline]
    unsafe fn run_stage2_pipeline(
        skel: *mut c_void,
        is_fresh_pose: bool,
        orig_upd: unsafe extern "C" fn(*mut c_void),
    ) {
        // 1. Apply ONLY `PostAnimPreSkinning` Stage-2 fallback; rebuild FK if written.
        let st2 = apply_stage2_pre_skin_to_live_skeleton(skel, is_fresh_pose);
        if !st2.matched {
            return;
        }
        if st2.pre_skin_written > 0 {
            orig_upd(skel);
        }
        // 2. Immediately snapshot pre-IK canonical world transforms into `PreIkActorPoseTable`.
        record_live_pre_ik_pose(skel);
        // 3. Apply `PostBasePoseProcedural` + `PostFacialAndHelper` layers; rebuild FK if written.
        let (post_base, post_facial) =
            apply_stage2_post_base_and_facial_to_live_skeleton(skel, is_fresh_pose);
        let post_written = post_base + post_facial;
        if post_written > 0 {
            orig_upd(skel);
        }
        // 4. Run arm-vs-torso/coat/gunbelt self-collision pushout (+ conditional FK rebuild).
        if st2.pre_expr_ran || st2.pre_skin_written > 0 || post_written > 0 {
            if let Some(ref sc) = st2.self_collision {
                if run_live_self_collision(skel, sc) > 0 {
                    orig_upd(skel);
                }
            }
        }
        // 5. Run live Stage-2 pelvis offset/axial Pass 1 + limb/head/spine IK Pass 2.
        run_live_pelvis_offset_and_ik(skel, is_fresh_pose, orig_upd);
    }

    #[inline]
    unsafe fn capture_cr_frame_census_for_task(task: *mut c_void, is_plural_expressions: bool) {
        let watch_ptr = CENSUS_WATCH_SKEL_PTR.load(Ordering::Acquire);
        if task.is_null() || watch_ptr == 0 {
            return;
        }
        let layout = load_cr_frame_layout();
        if !layout.is_verified() {
            return;
        }
        let task_addr = task as usize;
        let (creature_off, fd_off, pose_off) = if is_plural_expressions {
            (
                layout.exprs_task_creature_offset,
                layout.exprs_task_framedata_offset,
                layout.exprs_task_pose_entries_offset,
            )
        } else {
            (
                layout.expr_task_creature_offset,
                layout.expr_task_framedata_offset,
                layout.expr_task_pose_entries_offset,
            )
        };
        let res = seh::try_seh(|| {
            let creature_ptr = *((task_addr + creature_off) as *const usize);
            if !is_plausible_user_ptr(creature_ptr) {
                return None;
            }
            let skel_ptr = *((creature_ptr + layout.creature_skeleton_offset) as *const usize);
            if skel_ptr != watch_ptr {
                return None;
            }
            let total_bones =
                *((skel_ptr + SKEL_TOTAL_BONES_OFF.load(Ordering::Relaxed)) as *const u32);
            let fd_ptr = *((task_addr + fd_off) as *const usize);
            let pose_ptr = *((task_addr + pose_off) as *const usize);
            if total_bones == 0 || total_bones > 2048 || !is_plausible_user_ptr(fd_ptr) {
                return None;
            }
            let frame_size =
                *((fd_ptr + layout.framedata_frame_size_offset) as *const u16) as usize;
            if frame_size <= CR_FRAME_SENTINEL_RESERVE_BYTES {
                return None;
            }
            let safe_limit = frame_size - CR_FRAME_SENTINEL_RESERVE_BYTES;
            let num_dofs = *((fd_ptr + layout.framedata_num_dofs_offset) as *const u32) as usize;
            let dofs_ptr = *((fd_ptr + layout.framedata_dofs_offset) as *const usize);

            let mut rot_mask = [0u64; 20];
            let mut trans_mask = [0u64; 20];
            let has_pose_entries = is_plausible_user_ptr(pose_ptr);
            if has_pose_entries {
                let pe_len = (total_bones as usize) * layout.pose_entry_stride;
                let pe = core::slice::from_raw_parts(pose_ptr as *const u8, pe_len);
                let bone_cap = (total_bones as usize).min(1280);
                for bone_idx in 0..bone_cap {
                    let base = bone_idx * layout.pose_entry_stride;
                    let tw_idx = base + layout.pose_entry_trans_write_offset;
                    let rw_idx = base + layout.pose_entry_rot_write_offset;
                    if tw_idx + 2 <= pe.len() {
                        let tw = u16::from_le_bytes([pe[tw_idx], pe[tw_idx + 1]]) as usize;
                        if tw + 16 <= safe_limit {
                            trans_mask[bone_idx >> 6] |= 1u64 << (bone_idx & 63);
                        }
                    }
                    if rw_idx + 2 <= pe.len() {
                        let rw = u16::from_le_bytes([pe[rw_idx], pe[rw_idx + 1]]) as usize;
                        if rw + 16 <= safe_limit {
                            rot_mask[bone_idx >> 6] |= 1u64 << (bone_idx & 63);
                        }
                    }
                }
            }

            let mut mover_mask = 0u32;
            if num_dofs > 0 && num_dofs <= 4096 && is_plausible_user_ptr(dofs_ptr) {
                let dofs = core::slice::from_raw_parts(
                    dofs_ptr as *const u8,
                    num_dofs * layout.dof_stride,
                );
                for i in 0..num_dofs {
                    let base = i * layout.dof_stride;
                    let track = dofs[base + layout.dof_track_field];
                    let off_idx = base + layout.dof_offset_field;
                    if off_idx + 2 > dofs.len() {
                        continue;
                    }
                    let off = u16::from_le_bytes([dofs[off_idx], dofs[off_idx + 1]]) as usize;
                    if off + 16 <= safe_limit {
                        if track == layout.track_mover_translation {
                            mover_mask |= 1;
                        } else if track == layout.track_mover_rotation {
                            mover_mask |= 2;
                        }
                    }
                }
            }

            Some((
                skel_ptr,
                frame_size as u32,
                num_dofs as u32,
                has_pose_entries,
                mover_mask,
                rot_mask,
                trans_mask,
            ))
        });

        match res {
            Ok(Some((
                skel_ptr,
                frame_size,
                num_dofs,
                has_pose_entries,
                mover_mask,
                rot_mask,
                trans_mask,
            ))) => {
                CENSUS_FRAME_SIZE.fetch_max(frame_size, Ordering::Relaxed);
                CENSUS_NUM_DOFS.fetch_max(num_dofs, Ordering::Relaxed);
                if has_pose_entries {
                    CENSUS_HAS_POSE_ENTRIES.store(true, Ordering::Relaxed);
                }
                CENSUS_MOVER_MASK.fetch_or(mover_mask, Ordering::Relaxed);
                for i in 0..20 {
                    if rot_mask[i] != 0 {
                        CENSUS_ROT_MASK[i].fetch_or(rot_mask[i], Ordering::Relaxed);
                    }
                    if trans_mask[i] != 0 {
                        CENSUS_TRANS_MASK[i].fetch_or(trans_mask[i], Ordering::Relaxed);
                    }
                }
                CENSUS_CAPTURED_SKEL_PTR.store(skel_ptr, Ordering::Release);
                CENSUS_SAMPLES.fetch_add(1, Ordering::Release);
            }
            Ok(None) => {}
            Err(_) => {
                SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    unsafe extern "C" fn crmt_node_expressions_task_detour_entry(task: *mut c_void) -> u8 {
        IN_FLIGHT_DETOUR_CALLS.fetch_add(1, Ordering::AcqRel);
        if !task.is_null() {
            if CENSUS_WATCH_SKEL_PTR.load(Ordering::Relaxed) != 0 {
                let _ = crate::safety_gate::hook_entry_guard(|| {
                    capture_cr_frame_census_for_task(task, true);
                });
            }
            if WRITE_ENABLED.load(Ordering::Relaxed) && HAS_ACTIVE_OVERRIDES.load(Ordering::Acquire)
            {
                // Gate check + panic guard: pass straight through unless single-player is proved.
                let _ = crate::safety_gate::hook_entry_guard(|| {
                    apply_pre_expression_for_task(task, true);
                });
            }
        }
        let orig_va = ORIG_EXPRS_TASK_TRAMPOLINE_VA.load(Ordering::Acquire);
        let ret = if orig_va != 0 {
            let orig: unsafe extern "C" fn(*mut c_void) -> u8 =
                core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> u8>(
                    orig_va as usize,
                );
            orig(task)
        } else {
            1
        };
        IN_FLIGHT_DETOUR_CALLS.fetch_sub(1, Ordering::Release);
        ret
    }

    unsafe extern "C" fn crmt_node_expression_task_detour_entry(task: *mut c_void) -> u8 {
        IN_FLIGHT_DETOUR_CALLS.fetch_add(1, Ordering::AcqRel);
        if !task.is_null() {
            if CENSUS_WATCH_SKEL_PTR.load(Ordering::Relaxed) != 0 {
                let _ = crate::safety_gate::hook_entry_guard(|| {
                    capture_cr_frame_census_for_task(task, false);
                });
            }
            if WRITE_ENABLED.load(Ordering::Relaxed) && HAS_ACTIVE_OVERRIDES.load(Ordering::Acquire)
            {
                let _ = crate::safety_gate::hook_entry_guard(|| {
                    apply_pre_expression_for_task(task, false);
                });
            }
        }
        let orig_va = ORIG_EXPR_TASK_TRAMPOLINE_VA.load(Ordering::Acquire);
        let ret = if orig_va != 0 {
            let orig: unsafe extern "C" fn(*mut c_void) -> u8 =
                core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> u8>(
                    orig_va as usize,
                );
            orig(task)
        } else {
            1
        };
        IN_FLIGHT_DETOUR_CALLS.fetch_sub(1, Ordering::Release);
        ret
    }

    unsafe extern "C" fn cr_skeleton_update_detour_entry(skel: *mut c_void) {
        IN_FLIGHT_DETOUR_CALLS.fetch_add(1, Ordering::AcqRel);
        TOTAL_UPDATE_CALLS.fetch_add(1, Ordering::Relaxed);

        // `crFrame::FastPoseAndUpdate` owns the single authoritative Stage 2 pose + PostFacial +
        // self-collision + live IK pass for animated peds (preventing double-application on
        // secondary `crSkeleton::Update` passes). Only apply here if `ORIG_FAST_POSE_TRAMPOLINE_VA`
        // is not installed.
        let fallback_active = !skel.is_null()
            && ORIG_FAST_POSE_TRAMPOLINE_VA.load(Ordering::Relaxed) == 0
            && WRITE_ENABLED.load(Ordering::Relaxed)
            && HAS_ACTIVE_OVERRIDES.load(Ordering::Acquire);

        let orig_va = ORIG_TRAMPOLINE_VA.load(Ordering::Acquire);
        if orig_va != 0 {
            let orig: unsafe extern "C" fn(*mut c_void) =
                core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void)>(orig_va as usize);
            orig(skel);
            if fallback_active {
                let _ = crate::safety_gate::hook_entry_guard(|| {
                    run_stage2_pipeline(skel, false, orig);
                });
            }
        }

        IN_FLIGHT_DETOUR_CALLS.fetch_sub(1, Ordering::Release);
    }

    unsafe extern "C" fn cr_frame_fast_pose_detour_entry(
        skel: *mut c_void,
        frame_data: *const c_void,
        accel: *const c_void,
    ) {
        IN_FLIGHT_DETOUR_CALLS.fetch_add(1, Ordering::AcqRel);
        TOTAL_UPDATE_CALLS.fetch_add(1, Ordering::Relaxed);

        let orig_fp_va = ORIG_FAST_POSE_TRAMPOLINE_VA.load(Ordering::Acquire);
        if orig_fp_va != 0 {
            let orig: unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void) =
                core::mem::transmute::<
                    usize,
                    unsafe extern "C" fn(*mut c_void, *const c_void, *const c_void),
                >(orig_fp_va as usize);
            orig(skel, frame_data, accel);
        }

        if !skel.is_null()
            && WRITE_ENABLED.load(Ordering::Relaxed)
            && HAS_ACTIVE_OVERRIDES.load(Ordering::Acquire)
        {
            // Everything Backlot does after the game's own pose runs under the gate check and
            // panic guard; when the gate is not confirmed this entry is a plain pass-through.
            let _ = crate::safety_gate::hook_entry_guard(|| {
                let orig_upd_va = ORIG_TRAMPOLINE_VA.load(Ordering::Acquire);
                if orig_upd_va != 0 {
                    let orig_upd: unsafe extern "C" fn(*mut c_void) =
                        core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void)>(
                            orig_upd_va as usize,
                        );
                    run_stage2_pipeline(skel, true, orig_upd);
                }
            });
        }

        IN_FLIGHT_DETOUR_CALLS.fetch_sub(1, Ordering::Release);
    }

    #[derive(Debug)]
    pub struct InstalledCrSkeletonDetour {
        update_target_va: u64,
        update_original_bytes: Vec<u8>,
        fast_pose_target_va: u64,
        fast_pose_original_bytes: Vec<u8>,
        exprs_task_target_va: u64,
        exprs_task_original_bytes: Vec<u8>,
        expr_task_target_va: u64,
        expr_task_original_bytes: Vec<u8>,
        shim_hosted: bool,
    }

    impl InstalledCrSkeletonDetour {
        fn install_one(target_va: u64, detour_va: u64, label: &str) -> Result<(u64, Vec<u8>), String> {
            if target_va == 0 {
                return Err(format!("{label}: target_va is 0"));
            }
            let prologue = unsafe { detour::win32::read_code_prologue_32(target_va) }
                .map_err(|fault| format!("{label}: SEH fault reading prologue at 0x{target_va:x}: {fault}"))?;
            let trampoline_ptr = unsafe { detour::win32::alloc_trampoline_near(target_va, 128) };
            if trampoline_ptr.is_null() {
                return Err(format!("VirtualAlloc failed for {label} trampoline"));
            }
            let trampoline_va = trampoline_ptr as usize as u64;
            let patch = build_abs_jmp_detour(target_va, detour_va, &prologue, trampoline_va)
                .map_err(|e| format!("iced-x86 relocation failed for {label} at 0x{target_va:x}: {e}"))?;
            if patch.trampoline_bytes.len() > 128 {
                return Err(format!(
                    "relocated {label} trampoline too large ({} bytes)",
                    patch.trampoline_bytes.len()
                ));
            }
            unsafe {
                core::ptr::copy_nonoverlapping(
                    patch.trampoline_bytes.as_ptr(),
                    trampoline_ptr,
                    patch.trampoline_bytes.len(),
                );
                if !detour::win32::finalize_trampoline_rx(trampoline_ptr, 128) {
                    return Err(format!("VirtualProtect(RX) failed on {label} trampoline"));
                }
            }
            Ok((trampoline_va, patch.original_bytes))
        }

        pub fn install(
            update_va: u64,
            fast_pose_va: u64,
            handle_to_entity_va: u64,
            layout: SkeletonLayoutSpec,
            cr_frame: Option<(u64, u64, CrFrameLayoutSpec)>,
            queue: Arc<CrSkeletonWriteQueue>,
            write_enabled: bool,
        ) -> Result<Self, String> {
            let shim_hosted = crate::shim_host::is_shim_hosted();
            let (upd_tramp, upd_orig, fp_tramp, fp_orig, prev_upd_tramp, prev_fp_tramp) = if shim_hosted {
                SKEL_TRANSFORMS_OFF.store(layout.skel_transforms_offset, Ordering::Release);
                SKEL_PARENT_MATRIX_OFF.store(layout.skel_parent_matrix_offset, Ordering::Release);
                SKEL_TOTAL_BONES_OFF.store(layout.skel_total_bones_offset, Ordering::Release);
                UPDATE_VA.store(update_va, Ordering::Release);
                HANDLE_TO_ENTITY_VA.store(handle_to_entity_va, Ordering::Release);
                WRITE_ENABLED.store(write_enabled, Ordering::Release);

                let cell = ACTIVE_QUEUE.get_or_init(|| RwLock::new(None));
                if let Ok(mut guard) = cell.write() {
                    *guard = Some(queue);
                }

                let upd_tramp = crate::shim_host::shim_attach_detour_into_u64(
                    backlot_bridge::DetourSlotId::CrSkeletonUpdate,
                    update_va,
                    cr_skeleton_update_detour_entry as *const () as usize as u64,
                    &ORIG_TRAMPOLINE_VA,
                )
                .ok_or_else(|| "shim host missing".to_string())??;
                let fp_tramp = match crate::shim_host::shim_attach_detour_into_u64(
                    backlot_bridge::DetourSlotId::CrFrameFastPose,
                    fast_pose_va,
                    cr_frame_fast_pose_detour_entry as *const () as usize as u64,
                    &ORIG_FAST_POSE_TRAMPOLINE_VA,
                )
                .ok_or_else(|| "shim host missing".to_string())?
                {
                    Ok(v) => v,
                    Err(e) => {
                        crate::shim_host::shim_detach_detour(
                            backlot_bridge::DetourSlotId::CrSkeletonUpdate,
                        );
                        WRITE_ENABLED.store(false, Ordering::Release);
                        UPDATE_VA.store(0, Ordering::Release);
                        return Err(e);
                    }
                };
                (upd_tramp, Vec::new(), fp_tramp, Vec::new(), 0, 0)
            } else {
                let (upd_tramp, upd_orig) = Self::install_one(
                    update_va,
                    cr_skeleton_update_detour_entry as *const () as usize as u64,
                    "crSkeleton::Update",
                )?;
                let (fp_tramp, fp_orig) = Self::install_one(
                    fast_pose_va,
                    cr_frame_fast_pose_detour_entry as *const () as usize as u64,
                    "crFrame::FastPoseAndUpdate",
                )?;

                SKEL_TRANSFORMS_OFF.store(layout.skel_transforms_offset, Ordering::Release);
                SKEL_PARENT_MATRIX_OFF.store(layout.skel_parent_matrix_offset, Ordering::Release);
                SKEL_TOTAL_BONES_OFF.store(layout.skel_total_bones_offset, Ordering::Release);
                // Publish both trampolines BEFORE either jump is written: an entry is only
                // reachable through its jump, so it can never observe an empty slot
                // (`detour::publish_trampoline`, rule 1).
                let prev_upd_tramp = ORIG_TRAMPOLINE_VA.swap(upd_tramp, Ordering::AcqRel);
                let prev_fp_tramp = ORIG_FAST_POSE_TRAMPOLINE_VA.swap(fp_tramp, Ordering::AcqRel);
                UPDATE_VA.store(update_va, Ordering::Release);
                HANDLE_TO_ENTITY_VA.store(handle_to_entity_va, Ordering::Release);
                WRITE_ENABLED.store(write_enabled, Ordering::Release);

                let cell = ACTIVE_QUEUE.get_or_init(|| RwLock::new(None));
                if let Ok(mut guard) = cell.write() {
                    *guard = Some(queue);
                }
                (
                    upd_tramp,
                    upd_orig,
                    fp_tramp,
                    fp_orig,
                    prev_upd_tramp,
                    prev_fp_tramp,
                )
            };
            let _ = (upd_tramp, fp_tramp);

            if !shim_hosted {
                let upd_jmp = crate::encode_abs_jmp(
                    cr_skeleton_update_detour_entry as *const () as usize as u64,
                );
                let fp_jmp = crate::encode_abs_jmp(
                    cr_frame_fast_pose_detour_entry as *const () as usize as u64,
                );

                let mut upd_patch = upd_jmp.to_vec();
                upd_patch.resize(upd_orig.len(), 0x90);
                let mut fp_patch = fp_jmp.to_vec();
                fp_patch.resize(fp_orig.len(), 0x90);

                if let Err(e) =
                    unsafe { detour::win32::write_code_patch_guarded(update_va, &upd_patch) }
                {
                    // Neither jump was written, so neither entry became reachable through this
                    // install: put back what the slots held (zero, or older still-valid trampolines).
                    ORIG_TRAMPOLINE_VA.store(prev_upd_tramp, Ordering::Release);
                    ORIG_FAST_POSE_TRAMPOLINE_VA.store(prev_fp_tramp, Ordering::Release);
                    UPDATE_VA.store(0, Ordering::Release);
                    WRITE_ENABLED.store(false, Ordering::Release);
                    return Err(format!(
                        "write_code_patch failed for Update at 0x{update_va:x}: {e}"
                    ));
                }
                if let Err(e) =
                    unsafe { detour::win32::write_code_patch_guarded(fast_pose_va, &fp_patch) }
                {
                    // The Update jump is live. Take it out again first; its trampoline slot stays
                    // published because a call may already be inside the entry (rule 2). The
                    // FastPose jump was never written, so that slot goes back to its old value.
                    WRITE_ENABLED.store(false, Ordering::Release);
                    let update_restored =
                        unsafe { detour::win32::write_code_patch(update_va, &upd_orig) };
                    ORIG_FAST_POSE_TRAMPOLINE_VA.store(prev_fp_tramp, Ordering::Release);
                    UPDATE_VA.store(0, Ordering::Release);
                    return Err(format!(
                        "write_code_patch failed for FastPose at 0x{fast_pose_va:x}: {e}{}",
                        if update_restored {
                            ""
                        } else {
                            "; the Update detour could not be removed and stays as a pass-through"
                        }
                    ));
                }
            }

            INSTALLED.store(true, Ordering::Release);
            let mut inst = Self {
                update_target_va: update_va,
                update_original_bytes: upd_orig,
                fast_pose_target_va: fast_pose_va,
                fast_pose_original_bytes: fp_orig,
                exprs_task_target_va: 0,
                exprs_task_original_bytes: Vec::new(),
                expr_task_target_va: 0,
                expr_task_original_bytes: Vec::new(),
                shim_hosted,
            };

            if let Some((exprs_va, expr_va, cf_layout)) = cr_frame {
                // Stage 1 pre-expression hooks are optional accelerators; if installation fails,
                // keep Stage 2 active and fail closed on Stage 1.
                let _ = inst.attach_cr_frame_detours(exprs_va, expr_va, cf_layout);
            }

            Ok(inst)
        }

        pub fn attach_cr_frame_detours(
            &mut self,
            exprs_task_va: u64,
            expr_task_va: u64,
            cr_frame_layout: CrFrameLayoutSpec,
        ) -> Result<(), String> {
            if !cr_frame_layout.is_verified() {
                return Err("unverified CrFrameLayoutSpec".into());
            }
            store_cr_frame_layout(&cr_frame_layout);

            let mut installed_any = false;
            if exprs_task_va != 0 && self.exprs_task_target_va == 0 {
                let detour_va =
                    crmt_node_expressions_task_detour_entry as *const () as usize as u64;
                if self.shim_hosted {
                    let _ = crate::shim_host::shim_attach_detour_into_u64(
                        backlot_bridge::DetourSlotId::CrmtNodeExpressionsTask,
                        exprs_task_va,
                        detour_va,
                        &ORIG_EXPRS_TASK_TRAMPOLINE_VA,
                    )
                    .ok_or_else(|| "shim host missing".to_string())??;
                    self.exprs_task_target_va = exprs_task_va;
                    installed_any = true;
                } else {
                    let (tramp, orig) =
                        Self::install_one(exprs_task_va, detour_va, "crmtNodeExpressions::Task")?;
                    // Published before the jump is written; put back if the jump is refused.
                    let previous = ORIG_EXPRS_TASK_TRAMPOLINE_VA.swap(tramp, Ordering::AcqRel);
                    let jmp = crate::encode_abs_jmp(detour_va);
                    let mut patch = jmp.to_vec();
                    patch.resize(orig.len(), 0x90);
                    if let Err(e) =
                        unsafe { detour::win32::write_code_patch_guarded(exprs_task_va, &patch) }
                    {
                        ORIG_EXPRS_TASK_TRAMPOLINE_VA.store(previous, Ordering::Release);
                        return Err(format!(
                            "write_code_patch failed for crmtNodeExpressions::Task at 0x{exprs_task_va:x}: {e}"
                        ));
                    }
                    self.exprs_task_target_va = exprs_task_va;
                    self.exprs_task_original_bytes = orig;
                    installed_any = true;
                }
            }

            if expr_task_va != 0 && self.expr_task_target_va == 0 {
                let detour_va =
                    crmt_node_expression_task_detour_entry as *const () as usize as u64;
                if self.shim_hosted {
                    let _ = crate::shim_host::shim_attach_detour_into_u64(
                        backlot_bridge::DetourSlotId::CrmtNodeExpressionTask,
                        expr_task_va,
                        detour_va,
                        &ORIG_EXPR_TASK_TRAMPOLINE_VA,
                    )
                    .ok_or_else(|| "shim host missing".to_string())??;
                    self.expr_task_target_va = expr_task_va;
                    installed_any = true;
                } else {
                    let (tramp, orig) =
                        Self::install_one(expr_task_va, detour_va, "crmtNodeExpression::Task")?;
                    // Published before the jump is written; put back if the jump is refused.
                    let previous = ORIG_EXPR_TASK_TRAMPOLINE_VA.swap(tramp, Ordering::AcqRel);
                    let jmp = crate::encode_abs_jmp(detour_va);
                    let mut patch = jmp.to_vec();
                    patch.resize(orig.len(), 0x90);
                    if let Err(e) =
                        unsafe { detour::win32::write_code_patch_guarded(expr_task_va, &patch) }
                    {
                        ORIG_EXPR_TASK_TRAMPOLINE_VA.store(previous, Ordering::Release);
                        return Err(format!(
                            "write_code_patch failed for crmtNodeExpression::Task at 0x{expr_task_va:x}: {e}"
                        ));
                    }
                    self.expr_task_target_va = expr_task_va;
                    self.expr_task_original_bytes = orig;
                    installed_any = true;
                }
            }

            if installed_any {
                PRE_EXPR_INSTALLED.store(true, Ordering::Release);
            }
            Ok(())
        }

        pub fn uninstall(&mut self) {
            WRITE_ENABLED.store(false, Ordering::Release);
            HAS_ACTIVE_OVERRIDES.store(false, Ordering::Release);
            PRE_EXPR_INSTALLED.store(false, Ordering::Release);
            INSTALLED.store(false, Ordering::Release);

            if self.shim_hosted {
                crate::shim_host::shim_detach_detour(
                    backlot_bridge::DetourSlotId::CrmtNodeExpressionsTask,
                );
                crate::shim_host::shim_detach_detour(
                    backlot_bridge::DetourSlotId::CrmtNodeExpressionTask,
                );
                crate::shim_host::shim_detach_detour(backlot_bridge::DetourSlotId::CrFrameFastPose);
                crate::shim_host::shim_detach_detour(
                    backlot_bridge::DetourSlotId::CrSkeletonUpdate,
                );
                self.exprs_task_target_va = 0;
                self.expr_task_target_va = 0;
                self.fast_pose_target_va = 0;
                self.update_target_va = 0;
            } else {
                // 1. Restore the original bytes first, so no new call can enter a detour entry.
                //    A target whose restore was refused keeps its VA: the detour is still live
                //    there (as a pass-through, `WRITE_ENABLED` is off) and a later call may retry.
                Self::restore_one(&mut self.exprs_task_target_va, &self.exprs_task_original_bytes);
                Self::restore_one(&mut self.expr_task_target_va, &self.expr_task_original_bytes);
                Self::restore_one(&mut self.fast_pose_target_va, &self.fast_pose_original_bytes);
                Self::restore_one(&mut self.update_target_va, &self.update_original_bytes);
            }

            // 2. Wait up to 50 ms for any in-flight worker detour invocations to exit cleanly
            //    before clearing `ACTIVE_QUEUE`.
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
            let mut spins = 0u32;
            while IN_FLIGHT_DETOUR_CALLS.load(Ordering::Acquire) != 0 {
                if std::time::Instant::now() >= deadline {
                    break;
                }
                if spins < 64 {
                    core::hint::spin_loop();
                    spins += 1;
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }

            if let Some(cell) = ACTIVE_QUEUE.get() {
                if let Ok(mut guard) = cell.write() {
                    *guard = None;
                }
            }
            CF_VERIFIED.store(false, Ordering::Release);
            // 3. The four `ORIG_*_TRAMPOLINE_VA` slots are deliberately NOT cleared and the
            //    trampolines are not freed. `IN_FLIGHT_DETOUR_CALLS` cannot see a thread that
            //    took a detour jump just before the restore but has not incremented it yet;
            //    that thread still needs its slot to reach the game's function
            //    (`detour::publish_trampoline`, rule 2).
            UPDATE_VA.store(0, Ordering::Release);
            HANDLE_TO_ENTITY_VA.store(0, Ordering::Release);
        }

        /// Restores one detoured prologue. Clears `target_va` only when the bytes were written.
        fn restore_one(target_va: &mut u64, original_bytes: &[u8]) {
            if *target_va == 0 || original_bytes.is_empty() {
                return;
            }
            if unsafe { detour::win32::write_code_patch(*target_va, original_bytes) } {
                *target_va = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampled_object_rotation_skips_invalid_bones_without_inventing_identity() {
        for raw in [[0.0; 4], [1e-8; 4], [f32::NAN; 4], [f32::INFINITY; 4], [f32::MAX; 4]] {
            assert!(sampled_object_rotation(raw).is_none());
        }
        assert_eq!(sampled_object_rotation([0., 0., 0., 1.]), Some(glam::Quat::IDENTITY));
        let q = glam::Quat::from_rotation_x(0.7);
        assert!(sampled_object_rotation((q * 2.0).to_array()).unwrap().abs_diff_eq(q, 1e-6));
    }

    #[test]
    fn composite_parent_index_resolves_multi_sub_skeleton_offsets_and_attachments() {
        let make_bone = |bone_index: u16, parent_index: i16| LiveRestBone {
            bone_index,
            engine_bone_id: bone_index,
            parent_index,
            name: format!("SKEL_Test_{bone_index}"),
            default_rot: [0.0, 0.0, 0.0, 1.0],
            default_pos: [0.0; 3],
            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_rest_local_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
            retarget_obj_rot: [0.0, 0.0, 0.0, 1.0],
        };
        let snap = LiveEntitySkeletonSnapshot {
            entity_id: 1,
            entity_ptr: 0x10000,
            cr_skeleton_ptr: 0x20000,
            transforms_ptr: 0x30000,
            parent_matrix_ptr: 0x40000,
            num_sub_skeletons: 2,
            total_bones: 6,
            skel_scale: 1.0,
            parent_matrix: None,
            // Sub-skeleton 0: 3 bones (0..3), root
            // Sub-skeleton 1: 3 bones (3..6), attached to composite bone 1
            sub_skeleton_attachments: vec![(0, 3, 0), (1, 3, 1)],
            rest_bones: vec![
                make_bone(0, -1), // sub0 root
                make_bone(1, 0),  // sub0 child
                make_bone(2, 1),  // sub0 grandchild
                make_bone(3, -1), // sub1 root -> attaches to composite 1
                make_bone(4, 0),  // sub1 local parent 0 -> composite 3
                make_bone(5, 1),  // sub1 local parent 1 -> composite 4
            ],
            local_rotations: Vec::new(),
            local_positions: Vec::new(),
            object_positions: Vec::new(),
        };

        assert_eq!(snap.composite_parent_index(0), -1);
        assert_eq!(snap.composite_parent_index(1), 0);
        assert_eq!(snap.composite_parent_index(2), 1);
        assert_eq!(snap.composite_parent_index(3), 1);
        assert_eq!(snap.composite_parent_index(4), 3);
        assert_eq!(snap.composite_parent_index(5), 4);
        assert_eq!(snap.composite_parent_index(99), -1);
    }

    #[test]
    fn skel_root_world_rot_sampling_preserves_actor_facing_despite_rz_pi_rest_rot() {
        let pm_q = glam::Quat::from_rotation_z(0.65);
        let canon_root_q = (pm_q * glam::Quat::from_rotation_z(core::f32::consts::PI)).normalize();
        let rz_pi = glam::Quat::from_array(crate::cr_skeleton::DEFAULT_CANON_TO_REST_OBJ_ROT);

        // 1) RDR2 rig (`SKEL_ROOT.default_rot = R_z(pi)`, `canon_to_rest_q = I`):
        //    `rest_root_to_live_root = R_z(pi) * I^-1 = R_z(pi)`.
        let rdr2_rest_to_live = (rz_pi * glam::Quat::IDENTITY.conjugate()).normalize();

        // SKEL_ROOT: `live_rest_obj = R_z(pi) * R_z(pi) = I`; live object_rot = I -> exact canon_root_q!
        let rdr2_root_live_rest = (rdr2_rest_to_live * rz_pi).normalize().to_array();
        let root_wq = live_object_rot_to_canonical_world_rot(
            glam::Quat::IDENTITY,
            rdr2_root_live_rest,
            canon_root_q,
        );
        assert!(
            root_wq.angle_between(canon_root_q) < 1e-4,
            "SKEL_ROOT sampled world rot must match actor canon_root_q uniformly"
        );

        // SKEL_Pelvis on RDR2: `rest_obj = R_z(pi) * R_y(90 deg)` ->
        // `live_rest_obj = R_z(pi) * (R_z(pi) * R_y(90 deg)) = R_y(90 deg)`.
        // At live rest pose (`live_obj_rot = R_y(90 deg)`), uniform formula yields exact `canon_root_q`!
        let ry_90 = glam::Quat::from_rotation_y(core::f32::consts::FRAC_PI_2);
        let rdr2_pelvis_rest_obj = (rz_pi * ry_90).normalize();
        let rdr2_pelvis_live_rest = (rdr2_rest_to_live * rdr2_pelvis_rest_obj).normalize().to_array();
        let pelvis_wq = live_object_rot_to_canonical_world_rot(
            ry_90,
            rdr2_pelvis_live_rest,
            canon_root_q,
        );
        assert!(
            pelvis_wq.angle_between(canon_root_q) < 1e-4,
            "RDR2 SKEL_Pelvis at live rest pose must yield upright canon_root_q"
        );

        // Non-trivial canonical delta on RDR2 SKEL_Pelvis (e.g. 25 deg pitch + 15 deg yaw):
        // in live RAGE space (`+Y` forward), delta is `R_z(pi) * delta_canon * R_z(pi)^-1`.
        let delta_canon = (glam::Quat::from_rotation_z(0.26) * glam::Quat::from_rotation_x(0.44)).normalize();
        let delta_rage = (rz_pi * delta_canon * rz_pi.conjugate()).normalize();
        let live_pelvis_rotated = (delta_rage * ry_90).normalize();
        let pelvis_rot_wq = live_object_rot_to_canonical_world_rot(
            live_pelvis_rotated,
            rdr2_pelvis_live_rest,
            canon_root_q,
        );
        let expected_pelvis_wq = (canon_root_q * delta_canon).normalize();
        let rot_err = pelvis_rot_wq.angle_between(expected_pelvis_wq);
        assert!(
            rot_err < 1e-3 && pelvis_rot_wq.dot(expected_pelvis_wq).abs() > 0.999_999,
            "RDR2 SKEL_Pelvis with live delta must yield exact canon_root_q * delta_canon (err={rot_err:.6} rad)"
        );

        // 2) Standard `+Y`-forward rig (`SKEL_ROOT.default_rot = I`, `canon_to_rest_q = R_z(pi)`):
        //    `rest_root_to_live_root = R_z(pi) * R_z(pi)^-1 = I` -> `live_rest_obj = rest_obj`.
        let std_rest_to_live = (rz_pi * rz_pi.conjugate()).normalize();
        let std_root_live_rest = (std_rest_to_live * glam::Quat::IDENTITY).normalize().to_array();
        let std_pelvis_live_rest = (std_rest_to_live * ry_90).normalize().to_array();
        assert!(
            live_object_rot_to_canonical_world_rot(glam::Quat::IDENTITY, std_root_live_rest, canon_root_q)
                .angle_between(canon_root_q)
                < 1e-4
        );
        assert!(
            live_object_rot_to_canonical_world_rot(ry_90, std_pelvis_live_rest, canon_root_q)
                .angle_between(canon_root_q)
                < 1e-4
        );
    }

    #[test]
    fn cr_frame_aob_patterns_parse_cleanly() {
        for sig in [
            &RDR2_CRMT_NODE_EXPRESSIONS_TASK_SIG,
            &RDR2_CRMT_NODE_EXPRESSION_TASK_SIG,
            &RDR2_CRMT_MOTION_TREE_POSE_TASK_SIG,
        ] {
            assert!(!sig.patterns.is_empty(), "{} has no patterns", sig.symbol);
            for pat in sig.patterns {
                AobPattern::parse(pat)
                    .unwrap_or_else(|e| panic!("{} pattern failed to parse: {e}", sig.symbol));
            }
        }
    }
}
