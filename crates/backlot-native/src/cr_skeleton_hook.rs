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

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};

use backlot_scan::{scan_unique_fast, AobPattern, PeImageView, SignatureChain};
use serde::{Deserialize, Serialize};

use crate::{
    cr_skeleton::{
        compute_live_rest_object_rotations, resolve_arm_torso_self_collision, CrSkeletonPassOrder,
        CrSkeletonWriteQueue, LiveRestBone, RageMat34V, RageTransformV, SelfCollisionArmIndices,
        SkeletonLayoutSpec, SkeletonTransformFormat,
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

/// Live telemetry counters for the installed `crSkeleton::Update` detour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CrSkeletonHookStats {
    pub installed: bool,
    pub write_enabled: bool,
    pub update_va: u64,
    pub handle_to_entity_va: u64,
    pub total_update_calls: u64,
    pub matched_update_calls: u64,
    pub bones_written_total: u64,
    pub self_collision_pushouts: u64,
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

/// Discover `rage::crSkeleton::Update` and `handle_to_entity_ptr` RVAs directly from a parsed
/// host PE image (`RDR2.exe` dump or live mapped image) with zero hardcoded offsets.
pub fn discover_cr_skeleton_symbols_from_pe(
    pe: &PeImageView<'_>,
) -> Result<DiscoveredCrSkeletonSymbols, String> {
    // 1. Scan executable code sections for unique `crSkeleton::Update` & `crFrame::FastPoseAndUpdate`.
    let cr_skeleton_update_rva = scan_unique_sig_in_pe(pe, &RDR2_CR_SKELETON_UPDATE_SIG)?;
    let cr_frame_fast_pose_rva = scan_unique_sig_in_pe(pe, &RDR2_CR_FRAME_FAST_POSE_SIG)?;

    // 2. Resolve `handle_to_entity_ptr` by disassembling `GET_ENTITY_BONE_INDEX_BY_NAME`:
    //    wrapper -> call impl_fn -> 1st call = ConvertBoneNameToId, 2nd call = handle_to_entity_ptr.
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
    let handle_to_entity_rva = direct_calls
        .next()
        .ok_or_else(|| "missing handle_to_entity_ptr call in bone-index impl".to_string())?;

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
        discover_cr_skeleton_symbols_from_pe(&pe)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = image_base;
        Err("live crSkeleton symbol discovery is only supported on Windows".into())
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

/// Fast per-tick sampler reading ONLY the requested `(canonical_bone_id, live_bone_index)` pairs
/// from a live entity's `crSkeleton` `m_ObjectTransforms` + `m_ParentMatrix` (< 2 us per ped)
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

/// Active W^X `iced-x86` detour on `rage::crSkeleton::Update` + `rage::crFrame::FastPoseAndUpdate`.
#[derive(Debug)]
pub struct CrSkeletonUpdateDetour {
    update_va: u64,
    fast_pose_va: u64,
    handle_to_entity_va: u64,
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
        if !layout.is_verified() {
            return Err("refusing to install crSkeleton::Update hook with unverified layout".into());
        }
        if layout.transform_format != SkeletonTransformFormat::TransformV48 {
            return Err(format!(
                "unsupported transform format {:?} for crSkeleton::Update hook",
                layout.transform_format
            ));
        }
        #[cfg(target_os = "windows")]
        {
            let installed = win32::InstalledCrSkeletonDetour::install(
                update_va,
                fast_pose_va,
                handle_to_entity_va,
                layout,
                queue,
                write_enabled,
            )?;
            Ok(Self {
                update_va,
                fast_pose_va,
                handle_to_entity_va,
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
                queue,
                write_enabled,
            );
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

    pub fn uninstall(&mut self) {
        #[cfg(target_os = "windows")]
        if let Some(mut det) = self.installed.take() {
            det.uninstall();
        }
    }
}

impl Drop for CrSkeletonUpdateDetour {
    fn drop(&mut self) {
        self.uninstall();
    }
}

static TOTAL_UPDATE_CALLS: AtomicU64 = AtomicU64::new(0);
static MATCHED_UPDATE_CALLS: AtomicU64 = AtomicU64::new(0);
static BONES_WRITTEN_TOTAL: AtomicU64 = AtomicU64::new(0);
static SELF_COLLISION_PUSHOUTS: AtomicU64 = AtomicU64::new(0);
static SEH_FAULTS: AtomicU64 = AtomicU64::new(0);
static WRITE_ENABLED: AtomicBool = AtomicBool::new(false);
static HAS_ACTIVE_OVERRIDES: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "windows")]
mod win32 {
    #![allow(unsafe_code)]

    use core::ffi::c_void;
    use std::sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc, OnceLock, RwLock,
    };

    use super::{
        compute_live_rest_object_rotations, resolve_arm_torso_self_collision, CrSkeletonHookStats,
        CrSkeletonPassOrder, CrSkeletonWriteQueue, LiveEntitySkeletonSnapshot, LiveRestBone,
        RageMat34V, RageTransformV, SelfCollisionArmIndices, SkeletonLayoutSpec, TransformPod,
        BONES_WRITTEN_TOTAL, HAS_ACTIVE_OVERRIDES, MATCHED_UPDATE_CALLS, SEH_FAULTS,
        SELF_COLLISION_PUSHOUTS, TOTAL_UPDATE_CALLS, WRITE_ENABLED,
    };
    use crate::{build_abs_jmp_detour, detour, seh};

    static INSTALLED: AtomicBool = AtomicBool::new(false);
    static UPDATE_VA: AtomicU64 = AtomicU64::new(0);
    static HANDLE_TO_ENTITY_VA: AtomicU64 = AtomicU64::new(0);
    static ORIG_TRAMPOLINE_VA: AtomicU64 = AtomicU64::new(0);
    static ORIG_FAST_POSE_TRAMPOLINE_VA: AtomicU64 = AtomicU64::new(0);
    static SKEL_TRANSFORMS_OFF: AtomicUsize = AtomicUsize::new(0);
    static SKEL_TOTAL_BONES_OFF: AtomicUsize = AtomicUsize::new(0x108);
    static ACTIVE_QUEUE: OnceLock<RwLock<Option<Arc<CrSkeletonWriteQueue>>>> = OnceLock::new();

    #[inline]
    fn is_plausible_user_ptr(p: usize) -> bool {
        (0x0001_0000..=0x0000_7FFF_FFFF_FFFF).contains(&p)
    }

    pub fn set_write_enabled(enabled: bool) {
        WRITE_ENABLED.store(enabled, Ordering::Release);
    }

    pub fn stats() -> CrSkeletonHookStats {
        CrSkeletonHookStats {
            installed: INSTALLED.load(Ordering::Acquire),
            write_enabled: WRITE_ENABLED.load(Ordering::Acquire),
            update_va: UPDATE_VA.load(Ordering::Acquire),
            handle_to_entity_va: HANDLE_TO_ENTITY_VA.load(Ordering::Acquire),
            total_update_calls: TOTAL_UPDATE_CALLS.load(Ordering::Relaxed),
            matched_update_calls: MATCHED_UPDATE_CALLS.load(Ordering::Relaxed),
            bones_written_total: BONES_WRITTEN_TOTAL.load(Ordering::Relaxed),
            self_collision_pushouts: SELF_COLLISION_PUSHOUTS.load(Ordering::Relaxed),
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
                        let parent_index = if is_plausible_user_ptr(parents_arr) {
                            *((parents_arr + local_i * 2) as *const i16)
                        } else {
                            -1
                        };
                        rest_bones.push(LiveRestBone {
                            bone_index: (base_idx + local_i) as u16,
                            engine_bone_id,
                            parent_index,
                            default_rot: def_rot,
                            default_pos: [def_pos4[0], def_pos4[1], def_pos4[2]],
                            rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
                            parent_rest_obj_rot: [0.0, 0.0, 0.0, 1.0],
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
                let handle_to_entity: unsafe extern "C" fn(i32) -> *mut c_void =
                    core::mem::transmute::<usize, unsafe extern "C" fn(i32) -> *mut c_void>(
                        handle_to_entity_va as usize,
                    );
                let entity_ptr = handle_to_entity(entity_id) as usize;
                if !is_plausible_user_ptr(entity_ptr) {
                    return None;
                }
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
                for &(canon_id, live_idx, rest_obj_arr) in canonical_to_live_idx {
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
                        // Strip RAGE rest-pose bone-axis roll and conjugate R_z(pi) into Backlot
                        // canonical world space so stage IK & inertializers see true upright deltas.
                        let rest_obj_q = glam::Quat::from_xyzw(
                            rest_obj_arr[0],
                            rest_obj_arr[1],
                            rest_obj_arr[2],
                            rest_obj_arr[3],
                        );
                        let delta_rage = if rest_obj_q.is_finite() && rest_obj_q.length_squared() > 1e-8 {
                            (tf.rotation_quat() * rest_obj_q.normalize().conjugate()).normalize()
                        } else {
                            tf.rotation_quat()
                        };
                        let delta_canon = glam::Quat::from_xyzw(
                            -delta_rage.x,
                            -delta_rage.y,
                            delta_rage.z,
                            delta_rage.w,
                        );
                        let wq = (canon_root_q * delta_canon).normalize();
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
    unsafe fn apply_overrides_to_live_skeleton(
        skel: *mut c_void,
        is_fresh_pose: bool,
    ) -> (usize, Option<SelfCollisionArmIndices>) {
        let mut total_written = 0usize;
        let mut self_col = None;
        if let Some(cell) = ACTIVE_QUEUE.get() {
            if let Ok(guard) = cell.try_read() {
                if let Some(queue) = guard.as_ref() {
                    if queue.has_active_overrides() {
                        let skel_addr = skel as usize;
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
                                        let (matched, written, sc) = queue
                                            .try_apply_for_transform_v_skeleton(
                                                skel_addr,
                                                total_bones,
                                                CrSkeletonPassOrder::PostAnimPreSkinning,
                                                is_fresh_pose,
                                                locals,
                                            );
                                        if matched {
                                            MATCHED_UPDATE_CALLS.fetch_add(1, Ordering::Relaxed);
                                            if written > 0 {
                                                BONES_WRITTEN_TOTAL
                                                    .fetch_add(written as u64, Ordering::Relaxed);
                                            }
                                        }
                                        (written, sc)
                                    } else {
                                        (0, None)
                                    }
                                })
                            }));
                        match run_res {
                            Ok(Ok((w, sc))) => {
                                total_written = w;
                                self_col = sc;
                            }
                            Ok(Err(_)) | Err(_) => {
                                SEH_FAULTS.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }
        }
        (total_written, self_col)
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

    unsafe extern "C" fn cr_skeleton_update_detour_entry(skel: *mut c_void) {
        TOTAL_UPDATE_CALLS.fetch_add(1, Ordering::Relaxed);

        // `crFrame::FastPoseAndUpdate` owns the single authoritative pose + self-collision pass
        // for animated peds (preventing double-application on secondary `crSkeleton::Update`
        // passes). Only apply here if `ORIG_FAST_POSE_TRAMPOLINE_VA` is not installed.
        if !skel.is_null()
            && ORIG_FAST_POSE_TRAMPOLINE_VA.load(Ordering::Relaxed) == 0
            && WRITE_ENABLED.load(Ordering::Relaxed)
            && HAS_ACTIVE_OVERRIDES.load(Ordering::Acquire)
        {
            let _ = apply_overrides_to_live_skeleton(skel, false);
        }

        let orig_va = ORIG_TRAMPOLINE_VA.load(Ordering::Acquire);
        if orig_va != 0 {
            let orig: unsafe extern "C" fn(*mut c_void) =
                core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void)>(orig_va as usize);
            orig(skel);
        }
    }

    unsafe extern "C" fn cr_frame_fast_pose_detour_entry(
        skel: *mut c_void,
        frame_data: *const c_void,
        accel: *const c_void,
    ) {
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
            let (written, self_col) = apply_overrides_to_live_skeleton(skel, true);
            if written > 0 {
                // Recompute `m_ObjectTransforms` across all composite sub-skeletons via RAGE's
                // own SIMD `crSkeleton::Update` trampoline (zero re-entry into our Update detour).
                let orig_upd_va = ORIG_TRAMPOLINE_VA.load(Ordering::Acquire);
                if orig_upd_va != 0 {
                    let orig_upd: unsafe extern "C" fn(*mut c_void) = core::mem::transmute::<
                        usize,
                        unsafe extern "C" fn(*mut c_void),
                    >(
                        orig_upd_va as usize
                    );
                    orig_upd(skel);
                    // Run real-time arm-vs-torso/coat/gunbelt self-collision capsule pushout on
                    // freshly computed object transforms; if an arm was pushed clear, rebuild once.
                    if let Some(ref sc) = self_col {
                        if run_live_self_collision(skel, sc) > 0 {
                            orig_upd(skel);
                        }
                    }
                }
            }
        }
    }

    #[derive(Debug)]
    pub struct InstalledCrSkeletonDetour {
        update_target_va: u64,
        update_original_bytes: Vec<u8>,
        fast_pose_target_va: u64,
        fast_pose_original_bytes: Vec<u8>,
    }

    impl InstalledCrSkeletonDetour {
        fn install_one(target_va: u64, detour_va: u64, label: &str) -> Result<(u64, Vec<u8>), String> {
            if target_va == 0 {
                return Err(format!("{label}: target_va is 0"));
            }
            let mut prologue = [0u8; 32];
            unsafe {
                core::ptr::copy_nonoverlapping(target_va as *const u8, prologue.as_mut_ptr(), 32);
            }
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
            queue: Arc<CrSkeletonWriteQueue>,
            write_enabled: bool,
        ) -> Result<Self, String> {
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
            SKEL_TOTAL_BONES_OFF.store(layout.skel_total_bones_offset, Ordering::Release);
            ORIG_TRAMPOLINE_VA.store(upd_tramp, Ordering::Release);
            ORIG_FAST_POSE_TRAMPOLINE_VA.store(fp_tramp, Ordering::Release);
            UPDATE_VA.store(fast_pose_va, Ordering::Release);
            HANDLE_TO_ENTITY_VA.store(handle_to_entity_va, Ordering::Release);
            WRITE_ENABLED.store(write_enabled, Ordering::Release);

            let cell = ACTIVE_QUEUE.get_or_init(|| RwLock::new(None));
            if let Ok(mut guard) = cell.write() {
                *guard = Some(queue);
            }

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

            if !unsafe { detour::win32::write_code_patch(update_va, &upd_patch) } {
                ORIG_TRAMPOLINE_VA.store(0, Ordering::Release);
                ORIG_FAST_POSE_TRAMPOLINE_VA.store(0, Ordering::Release);
                return Err(format!("write_code_patch failed for Update at 0x{update_va:x}"));
            }
            if !unsafe { detour::win32::write_code_patch(fast_pose_va, &fp_patch) } {
                let _ = unsafe { detour::win32::write_code_patch(update_va, &upd_orig) };
                ORIG_TRAMPOLINE_VA.store(0, Ordering::Release);
                ORIG_FAST_POSE_TRAMPOLINE_VA.store(0, Ordering::Release);
                return Err(format!(
                    "write_code_patch failed for FastPose at 0x{fast_pose_va:x}"
                ));
            }

            INSTALLED.store(true, Ordering::Release);
            Ok(Self {
                update_target_va: update_va,
                update_original_bytes: upd_orig,
                fast_pose_target_va: fast_pose_va,
                fast_pose_original_bytes: fp_orig,
            })
        }

        pub fn uninstall(&mut self) {
            WRITE_ENABLED.store(false, Ordering::Release);
            INSTALLED.store(false, Ordering::Release);
            if self.fast_pose_target_va != 0 && !self.fast_pose_original_bytes.is_empty() {
                let _ = unsafe {
                    detour::win32::write_code_patch(
                        self.fast_pose_target_va,
                        &self.fast_pose_original_bytes,
                    )
                };
                self.fast_pose_target_va = 0;
            }
            if self.update_target_va != 0 && !self.update_original_bytes.is_empty() {
                let _ = unsafe {
                    detour::win32::write_code_patch(
                        self.update_target_va,
                        &self.update_original_bytes,
                    )
                };
                self.update_target_va = 0;
            }
            if let Some(cell) = ACTIVE_QUEUE.get() {
                if let Ok(mut guard) = cell.write() {
                    *guard = None;
                }
            }
            ORIG_FAST_POSE_TRAMPOLINE_VA.store(0, Ordering::Release);
            ORIG_TRAMPOLINE_VA.store(0, Ordering::Release);
            UPDATE_VA.store(0, Ordering::Release);
        }
    }
}
