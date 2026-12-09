//! Data-driven CPU `phBoundComposite` / `phBoundCapsule` ragdoll bounds reader and
//! sub-10 µs directional `SkeletonMetrics` auto-calibrator for RAGE 8/9 peds.
//!
//! Safety invariants:
//! - Zero hardcoded game-specific RVAs: uses the signature-discovered `handle_to_entity_va`.
//! - Data-driven [`RagdollBoundsLayoutSpec`]: `gta6_rage9_unverified()` is zeroed and fails closed.
//! - Zero Rust `Drop` locals inside `seh::try_seh`: live reads populate a fixed stack buffer
//!   `[RagdollCapsule; MAX_RAGDOLL_CAPSULES]` before converting to `Vec` outside SEH.

use backlot_bridge::{quantize_mm_5, SkeletonMetrics};
use serde::{Deserialize, Serialize};

/// Maximum ragdoll capsule parts read per composite physics bound.
pub const MAX_RAGDOLL_CAPSULES: usize = 64;

/// Data-driven struct layout specification for `CEntity` -> `fragInst` -> `phBoundComposite` ->
/// `phBoundCapsule`.
///
/// `gta6_rage9_unverified()` stays zeroed and fails closed until Day-1 AddressLib verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RagdollBoundsLayoutSpec {
    /// Virtual table byte offset for `CEntity::GetFragInst()` (RDR2: `0xB8`).
    pub frag_inst_vtable_offset: usize,
    /// Offset from `phInst*`/`fragInst*` to `phArchetype*` (RDR2: `0x08`).
    pub ph_inst_archetype_offset: usize,
    /// Offset from `phArchetype*` to `phBound*` (RDR2: `0x20`).
    pub ph_archetype_bound_offset: usize,
    /// Offset from `fragInst*` to `fragCacheEntry*` (RDR2: `0x128`).
    pub frag_cache_offset: usize,
    /// Offset from `fragCacheEntry*` to `phBoundComposite*` (RDR2: `0x158`).
    pub frag_cache_bound_composite_offset: usize,
    /// Offset inside `phBound` to `u8 m_Type` (RDR2: `0x10`).
    pub bound_type_offset: usize,
    /// `phBound::COMPOSITE` enum discriminant (RDR2: `6`).
    pub composite_type_id: u8,
    /// `phBound::CAPSULE` enum discriminant (RDR2: `1`).
    pub capsule_type_id: u8,
    /// Offset inside `phBoundComposite` to `phBound** m_Bounds` (RDR2: `0x70`).
    pub composite_bounds_offset: usize,
    /// Offset inside `phBoundComposite` to `Mat34V* m_CurrentMatrices` (RDR2: `0x78`).
    pub composite_matrices_offset: usize,
    /// Offset inside `phBoundComposite` to `u16 m_NumBounds` (RDR2: `0x9A`).
    pub composite_num_bounds_offset: usize,
    /// Offset inside `phBoundCapsule` to `f32 m_CapsuleRadius` (RDR2: `0x2C`).
    pub capsule_radius_offset: usize,
    /// Offset inside `phBound` to `f32 m_RadiusAroundCentroid` (RDR2: `0x14`).
    pub capsule_radius_around_centroid_offset: usize,
    /// Offset inside `phBound` to `Vec3V m_CentroidOffset` (RDR2: `0x40`).
    pub capsule_centroid_offset: usize,
}

impl RagdollBoundsLayoutSpec {
    /// Verified retail RDR2 (`RAGE 8`) `phBoundComposite` & `phBoundCapsule` layout.
    pub const fn rdr2_rage8() -> Self {
        Self {
            frag_inst_vtable_offset: 0xB8,
            ph_inst_archetype_offset: 0x08,
            ph_archetype_bound_offset: 0x20,
            frag_cache_offset: 0x128,
            frag_cache_bound_composite_offset: 0x158,
            bound_type_offset: 0x10,
            composite_type_id: 6,
            capsule_type_id: 1,
            composite_bounds_offset: 0x70,
            composite_matrices_offset: 0x78,
            composite_num_bounds_offset: 0x9A,
            capsule_radius_offset: 0x2C,
            capsule_radius_around_centroid_offset: 0x14,
            capsule_centroid_offset: 0x40,
        }
    }

    /// Fail-closed unverified GTA VI (`RAGE 9`) placeholder layout (zeroed offsets).
    pub const fn gta6_rage9_unverified() -> Self {
        Self {
            frag_inst_vtable_offset: 0,
            ph_inst_archetype_offset: 0,
            ph_archetype_bound_offset: 0,
            frag_cache_offset: 0,
            frag_cache_bound_composite_offset: 0,
            bound_type_offset: 0,
            composite_type_id: 0,
            capsule_type_id: 0,
            composite_bounds_offset: 0,
            composite_matrices_offset: 0,
            composite_num_bounds_offset: 0,
            capsule_radius_offset: 0,
            capsule_radius_around_centroid_offset: 0,
            capsule_centroid_offset: 0,
        }
    }

    /// Returns `true` when all required offsets are non-zero and safe for live probing.
    pub const fn is_verified(&self) -> bool {
        self.frag_inst_vtable_offset != 0
            && self.composite_bounds_offset != 0
            && self.composite_matrices_offset != 0
            && self.composite_num_bounds_offset != 0
            && self.capsule_radius_offset != 0
            && self.composite_type_id != 0
            && self.capsule_type_id != 0
    }
}

/// Single CPU physics capsule extracted from a live ped's `phBoundComposite` in RAGE character
/// object space (`+X` lateral, `+Y` anterior/forward, `-Y` posterior/rear, `+Z` up).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RagdollCapsule {
    pub part_index: u16,
    pub center_local: [f32; 3],
    pub axis_local: [f32; 3],
    pub radius_m: f32,
    pub half_height_m: f32,
    pub radius_around_centroid_m: f32,
}

impl RagdollCapsule {
    #[inline]
    pub fn is_valid(&self) -> bool {
        self.center_local.iter().all(|v| v.is_finite())
            && self.axis_local.iter().all(|v| v.is_finite())
            && self.radius_m.is_finite()
            && self.half_height_m.is_finite()
            && (0.015..=0.45).contains(&self.radius_m)
            && (0.0..=1.2).contains(&self.half_height_m)
    }
}

/// Safely read all `phBoundCapsule` parts from a live entity's `phBoundComposite` on the host
/// script fiber under MSVC SEH protection (zero `Drop` guards inside `seh::try_seh`).
pub fn read_live_ragdoll_capsules(
    handle_to_entity_va: u64,
    entity_id: i32,
    layout: &RagdollBoundsLayoutSpec,
) -> Result<Vec<RagdollCapsule>, String> {
    if !layout.is_verified() {
        return Err("RagdollBoundsLayoutSpec is not verified".into());
    }
    if handle_to_entity_va == 0 {
        return Err("handle_to_entity_va is 0".into());
    }
    if entity_id == 0 {
        return Err("entity_id is 0".into());
    }

    #[cfg(target_os = "windows")]
    {
        win32::read_live_ragdoll_capsules_win32(handle_to_entity_va, entity_id, layout)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("live ragdoll bounds reading is only supported on Windows".into())
    }
}

#[cfg(target_os = "windows")]
mod win32 {
    #![allow(unsafe_code)]

    use core::ffi::c_void;

    use super::{RagdollBoundsLayoutSpec, RagdollCapsule, MAX_RAGDOLL_CAPSULES};
    use crate::{cr_skeleton::RageMat34V, seh};

    #[inline]
    fn is_plausible_user_ptr(p: usize) -> bool {
        (0x0001_0000..=0x0000_7FFF_FFFF_FFFF).contains(&p)
    }

    pub fn read_live_ragdoll_capsules_win32(
        handle_to_entity_va: u64,
        entity_id: i32,
        layout: &RagdollBoundsLayoutSpec,
    ) -> Result<Vec<RagdollCapsule>, String> {
        // Copy-only stack buffer so ZERO Rust `Drop` types exist inside `seh::try_seh`.
        let layout_copy = *layout;
        let probe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            seh::try_seh(|| unsafe {
                let mut out_buf = [RagdollCapsule::default(); MAX_RAGDOLL_CAPSULES];
                let mut out_count = 0usize;

                let handle_to_entity: unsafe extern "C" fn(i32) -> *mut c_void =
                    core::mem::transmute::<usize, unsafe extern "C" fn(i32) -> *mut c_void>(
                        handle_to_entity_va as usize,
                    );
                let entity_ptr = handle_to_entity(entity_id) as usize;
                if !is_plausible_user_ptr(entity_ptr) {
                    return (out_buf, 0usize, 1u8);
                }

                let vtable = *(entity_ptr as *const usize);
                if !is_plausible_user_ptr(vtable) {
                    return (out_buf, 0usize, 2u8);
                }
                let get_frag_fn_va =
                    *((vtable + layout_copy.frag_inst_vtable_offset) as *const usize);
                if !is_plausible_user_ptr(get_frag_fn_va) {
                    return (out_buf, 0usize, 3u8);
                }
                let get_frag: unsafe extern "C" fn(*mut c_void) -> *mut c_void =
                    core::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> *mut c_void>(
                        get_frag_fn_va,
                    );
                let frag_inst = get_frag(entity_ptr as *mut c_void) as usize;
                if !is_plausible_user_ptr(frag_inst) {
                    return (out_buf, 0usize, 4u8);
                }

                // Prefer active `fragCacheEntry -> phBoundComposite*`, falling back to
                // `phInst -> phArchetype -> phBound*` when the cache entry is not resident.
                let mut comp_ptr = 0usize;
                if layout_copy.frag_cache_offset != 0
                    && layout_copy.frag_cache_bound_composite_offset != 0
                {
                    let cache_entry = *((frag_inst + layout_copy.frag_cache_offset) as *const usize);
                    if is_plausible_user_ptr(cache_entry) {
                        let cand = *((cache_entry + layout_copy.frag_cache_bound_composite_offset)
                            as *const usize);
                        if is_plausible_user_ptr(cand)
                            && *((cand + layout_copy.bound_type_offset) as *const u8)
                                == layout_copy.composite_type_id
                        {
                            comp_ptr = cand;
                        }
                    }
                }
                if !is_plausible_user_ptr(comp_ptr)
                    && layout_copy.ph_inst_archetype_offset != 0
                    && layout_copy.ph_archetype_bound_offset != 0
                {
                    let arch =
                        *((frag_inst + layout_copy.ph_inst_archetype_offset) as *const usize);
                    if is_plausible_user_ptr(arch) {
                        let cand = *((arch + layout_copy.ph_archetype_bound_offset) as *const usize);
                        if is_plausible_user_ptr(cand)
                            && *((cand + layout_copy.bound_type_offset) as *const u8)
                                == layout_copy.composite_type_id
                        {
                            comp_ptr = cand;
                        }
                    }
                }
                if !is_plausible_user_ptr(comp_ptr) {
                    return (out_buf, 0usize, 5u8);
                }

                let num_bounds =
                    *((comp_ptr + layout_copy.composite_num_bounds_offset) as *const u16) as usize;
                let bounds_arr =
                    *((comp_ptr + layout_copy.composite_bounds_offset) as *const usize);
                let matrices_arr =
                    *((comp_ptr + layout_copy.composite_matrices_offset) as *const usize);
                if num_bounds == 0
                    || num_bounds > 256
                    || !is_plausible_user_ptr(bounds_arr)
                    || !is_plausible_user_ptr(matrices_arr)
                {
                    return (out_buf, 0usize, 6u8);
                }

                let cap = num_bounds.min(MAX_RAGDOLL_CAPSULES);
                for idx in 0..cap {
                    let child = *((bounds_arr + idx * 8) as *const usize);
                    if !is_plausible_user_ptr(child) {
                        continue;
                    }
                    let btype = *((child + layout_copy.bound_type_offset) as *const u8);
                    if btype != layout_copy.capsule_type_id {
                        continue;
                    }
                    let radius_m =
                        core::ptr::read_unaligned((child + layout_copy.capsule_radius_offset) as *const f32);
                    let rac_m = core::ptr::read_unaligned(
                        (child + layout_copy.capsule_radius_around_centroid_offset) as *const f32,
                    );
                    let centroid4 = core::ptr::read_unaligned(
                        (child + layout_copy.capsule_centroid_offset) as *const [f32; 4],
                    );
                    let mat = core::ptr::read_unaligned(
                        (matrices_arr + idx * core::mem::size_of::<RageMat34V>())
                            as *const RageMat34V,
                    );

                    let cx = mat.right[0] * centroid4[0]
                        + mat.forward[0] * centroid4[1]
                        + mat.up[0] * centroid4[2]
                        + mat.pos[0];
                    let cy = mat.right[1] * centroid4[0]
                        + mat.forward[1] * centroid4[1]
                        + mat.up[1] * centroid4[2]
                        + mat.pos[1];
                    let cz = mat.right[2] * centroid4[0]
                        + mat.forward[2] * centroid4[1]
                        + mat.up[2] * centroid4[2]
                        + mat.pos[2];

                    // RAGE `phBoundCapsule` aligns its longitudinal axis along local +Y (`mat.forward`).
                    let ax = mat.forward[0];
                    let ay = mat.forward[1];
                    let az = mat.forward[2];
                    let alen = (ax * ax + ay * ay + az * az).sqrt();
                    let axis_local = if alen.is_finite() && alen > 1e-5 {
                        [ax / alen, ay / alen, az / alen]
                    } else {
                        [0.0, 0.0, 1.0]
                    };
                    let half_height_m = if rac_m.is_finite() && radius_m.is_finite() {
                        (rac_m - radius_m).max(0.0)
                    } else {
                        0.0
                    };

                    let cap_entry = RagdollCapsule {
                        part_index: idx as u16,
                        center_local: [cx, cy, cz],
                        axis_local,
                        radius_m,
                        half_height_m,
                        radius_around_centroid_m: rac_m,
                    };
                    if cap_entry.is_valid() && out_count < MAX_RAGDOLL_CAPSULES {
                        out_buf[out_count] = cap_entry;
                        out_count += 1;
                    }
                }

                (out_buf, out_count, 0u8)
            })
        }));

        match probe {
            Ok(Ok((buf, count, 0))) => Ok(buf[..count].to_vec()),
            Ok(Ok((_, _, code))) => Err(format!(
                "entity {entity_id} has no readable phBoundComposite (stage={code})"
            )),
            Ok(Err(fault)) => Err(format!("SEH fault reading ragdoll bounds: {fault:?}")),
            Err(_) => Err("panic caught reading ragdoll bounds".into()),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct ZoneEnvelope {
    count: u32,
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
    max_single_depth_y: f32,
}

impl ZoneEnvelope {
    fn include(&mut self, c: &RagdollCapsule, ref_x: f32, ref_y: f32) {
        let ex = c.half_height_m * c.axis_local[0].abs() + c.radius_m;
        let ey = c.half_height_m * c.axis_local[1].abs() + c.radius_m;
        let cx = c.center_local[0] - ref_x;
        let cy = c.center_local[1] - ref_y;
        let x0 = cx - ex;
        let x1 = cx + ex;
        let y0 = cy - ey;
        let y1 = cy + ey;
        let single_depth_y = 2.0 * ey;
        if self.count == 0 {
            self.min_x = x0;
            self.max_x = x1;
            self.min_y = y0;
            self.max_y = y1;
            self.max_single_depth_y = single_depth_y;
        } else {
            self.min_x = self.min_x.min(x0);
            self.max_x = self.max_x.max(x1);
            self.min_y = self.min_y.min(y0);
            self.max_y = self.max_y.max(y1);
            self.max_single_depth_y = self.max_single_depth_y.max(single_depth_y);
        }
        self.count += 1;
    }

    /// Translation-invariant lateral span of the zone.
    fn width_m(&self) -> f32 {
        (self.max_x - self.min_x).max(0.0)
    }

    /// Translation-invariant anterior (`+Y`) and posterior (`-Y`) extents whose sum never exceeds
    /// the true physical front-to-back capsule thickness, even when live
    /// `fragCacheEntry::m_CurrentMatrices` are shifted or hunched/staggered in `phInst` space.
    fn ant_post_m(&self) -> (f32, f32) {
        let raw_span_y = (self.max_y - self.min_y).max(0.08);
        // Prevent two slouched/staggered spine capsules inside the same height band from adding
        // their forward lean offset into an artificial barrel-chest depth.
        let max_phys_span_y = (self.max_single_depth_y.max(0.08) * 1.15).max(0.08);
        let span_y = raw_span_y.min(max_phys_span_y);
        let y_ref = 0.0_f32.clamp(self.min_y + 0.25 * raw_span_y, self.max_y - 0.25 * raw_span_y);
        let ant_frac = ((self.max_y - y_ref) / raw_span_y).clamp(0.20, 0.80);
        (span_y * ant_frac, span_y * (1.0 - ant_frac))
    }
}

fn median_f32(vals: &mut [f32]) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(f32::total_cmp);
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        vals[mid]
    } else {
        0.5 * (vals[mid - 1] + vals[mid])
    }
}

#[inline]
fn meters_to_q5_mm(meters: f32, min_mm: u16, max_mm: u16) -> u16 {
    if !meters.is_finite() || meters <= 0.0 {
        return min_mm;
    }
    let raw = (meters * 1000.0).round().clamp(f32::from(min_mm), f32::from(max_mm)) as u16;
    quantize_mm_5(raw).clamp(min_mm, max_mm)
}

/// Pure-Rust sub-10 µs directional body-volume auto-calibrator refining `base` from CPU
/// `phBoundComposite` ragdoll capsules.
///
/// Updates directional `chest`, `belly`, and `pelvis` anterior/posterior/width measurements as
/// well as `arm_radius_mm` and `thigh_radius_mm`, quantized to 5 mm buckets with a refreshed
/// `SkeletonMetrics::hash`. Returns `base` untouched if no valid capsules are present.
pub fn calibrate_skeleton_metrics_from_capsules(
    base: SkeletonMetrics,
    capsules: &[RagdollCapsule],
) -> SkeletonMetrics {
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    let mut xs: Vec<f32> = Vec::with_capacity(capsules.len());
    let mut ys: Vec<f32> = Vec::with_capacity(capsules.len());

    for c in capsules {
        if !c.is_valid() {
            continue;
        }
        let ez = c.half_height_m * c.axis_local[2].abs() + c.radius_m;
        min_z = min_z.min(c.center_local[2] - ez);
        max_z = max_z.max(c.center_local[2] + ez);
        xs.push(c.center_local[0]);
        ys.push(c.center_local[1]);
    }
    if xs.is_empty() || !min_z.is_finite() || !max_z.is_finite() {
        return base;
    }

    let raw_span_z = max_z - min_z;
    // Posture guard: full-body sitting/crouching/prone NPCs (`>= 6` capsules) have collapsed
    // vertical ragdoll spans and forward-folded limbs; never corrupt cached standing
    // `SkeletonMetrics` from non-upright poses (while still permitting minimal torso-only fixtures).
    if xs.len() >= 6 && base.shoulder_height_mm > 0 {
        let expected_upright_m = (f32::from(base.shoulder_height_mm) / 1000.0) * 1.22;
        if raw_span_z < 0.72 * expected_upright_m {
            return base;
        }
    }

    let ref_x = median_f32(&mut xs);
    let ref_y = median_f32(&mut ys);
    let span_z = raw_span_z.max(0.60);
    let mut pelvis_env = ZoneEnvelope::default();
    let mut belly_env = ZoneEnvelope::default();
    let mut chest_env = ZoneEnvelope::default();

    let mut arm_r_sum = 0.0f32;
    let mut arm_r_cnt = 0u32;
    let mut thigh_r_sum = 0.0f32;
    let mut thigh_r_cnt = 0u32;

    for c in capsules {
        if !c.is_valid() {
            continue;
        }
        let h_frac = ((c.center_local[2] - min_z) / span_z).clamp(0.0, 1.0);
        let abs_x = (c.center_local[0] - ref_x).abs();

        // Central torso stack (`|x - ref_x| < 0.13 m`, radius `>= 75 mm` so crossed forearms,
        // hands, or weapon straps in front of the chest never pollute torso depth).
        if abs_x < 0.13 && c.radius_m >= 0.075 {
            if (0.44..=0.57).contains(&h_frac) {
                pelvis_env.include(c, ref_x, ref_y);
            } else if h_frac > 0.57 && h_frac <= 0.68 {
                belly_env.include(c, ref_x, ref_y);
            } else if h_frac > 0.68 && h_frac <= 0.84 {
                chest_env.include(c, ref_x, ref_y);
            }
        }

        // Thigh capsules (`0.05 <= |x - ref_x| <= 0.24`, lower-mid height).
        if (0.05..=0.24).contains(&abs_x) && (0.24..=0.47).contains(&h_frac) {
            thigh_r_sum += c.radius_m;
            thigh_r_cnt += 1;
        }

        // Upper-arm / forearm capsules (`|x - ref_x| >= 0.16`, upper torso height).
        if abs_x >= 0.16 && (0.48..=0.84).contains(&h_frac) {
            arm_r_sum += c.radius_m;
            arm_r_cnt += 1;
        }
    }

    let mut out = base;
    let mut modified = false;

    if chest_env.count > 0 {
        let (ant_m, post_m) = chest_env.ant_post_m();
        out.chest_anterior_mm = meters_to_q5_mm(ant_m, 40, 320);
        out.chest_posterior_mm = meters_to_q5_mm(post_m, 40, 260);
        out.chest_depth_mm = out.chest_anterior_mm.saturating_add(out.chest_posterior_mm);
        out.chest_width_mm = meters_to_q5_mm(chest_env.width_m(), 180, 620);
        modified = true;
    }

    if belly_env.count > 0 {
        let (ant_m, post_m) = belly_env.ant_post_m();
        out.belly_anterior_mm = meters_to_q5_mm(ant_m, 40, 360);
        out.belly_posterior_mm = meters_to_q5_mm(post_m, 40, 260);
        out.belly_depth_mm = out.belly_anterior_mm.saturating_add(out.belly_posterior_mm);
        out.waist_width_mm = meters_to_q5_mm(belly_env.width_m(), 160, 640);
        modified = true;
    }

    if pelvis_env.count > 0 {
        let (ant_m, post_m) = pelvis_env.ant_post_m();
        out.pelvis_anterior_mm = meters_to_q5_mm(ant_m, 40, 300);
        out.pelvis_posterior_mm = meters_to_q5_mm(post_m, 45, 320);
        out.pelvis_depth_mm = out.pelvis_anterior_mm.saturating_add(out.pelvis_posterior_mm);
        out.hip_width_mm = meters_to_q5_mm(pelvis_env.width_m(), 180, 620);
        modified = true;
    }

    if arm_r_cnt > 0 {
        out.arm_radius_mm = meters_to_q5_mm(arm_r_sum / arm_r_cnt as f32, 25, 110);
        modified = true;
    }
    if thigh_r_cnt > 0 {
        out.thigh_radius_mm = meters_to_q5_mm(thigh_r_sum / thigh_r_cnt as f32, 40, 160);
        modified = true;
    }

    if modified {
        out.torso_depth_mm = out.chest_depth_mm.max(out.belly_depth_mm);
        out.limb_radius_mm = quantize_mm_5(
            ((u32::from(out.effective_arm_radius_mm()) + u32::from(out.effective_thigh_radius_mm()))
                / 2) as u16,
        );
        out.recompute_hash();
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_capsule(
        part_index: u16,
        center: [f32; 3],
        axis: [f32; 3],
        radius: f32,
        half_height: f32,
    ) -> RagdollCapsule {
        RagdollCapsule {
            part_index,
            center_local: center,
            axis_local: axis,
            radius_m: radius,
            half_height_m: half_height,
            radius_around_centroid_m: radius + half_height,
        }
    }

    #[test]
    fn layout_spec_rdr2_verified_and_gta6_fails_closed() {
        let rdr2 = RagdollBoundsLayoutSpec::rdr2_rage8();
        assert!(rdr2.is_verified());
        assert_eq!(rdr2.frag_inst_vtable_offset, 0xB8);
        assert_eq!(rdr2.frag_cache_bound_composite_offset, 0x158);
        assert_eq!(rdr2.composite_type_id, 6);
        assert_eq!(rdr2.capsule_type_id, 1);
        assert_eq!(rdr2.composite_bounds_offset, 0x70);
        assert_eq!(rdr2.composite_matrices_offset, 0x78);
        assert_eq!(rdr2.composite_num_bounds_offset, 0x9A);
        assert_eq!(rdr2.capsule_radius_offset, 0x2C);
        assert_eq!(rdr2.capsule_radius_around_centroid_offset, 0x14);
        assert_eq!(rdr2.capsule_centroid_offset, 0x40);

        let gta6 = RagdollBoundsLayoutSpec::gta6_rage9_unverified();
        assert!(!gta6.is_verified());
        assert!(read_live_ragdoll_capsules(0x7FF7_0001_0000, 42, &gta6).is_err());
    }

    #[test]
    fn calibrate_skeleton_metrics_from_capsules_refines_directional_volumes_and_limbs() {
        let base = SkeletonMetrics::preset_average();
        // Empty / invalid capsules preserve base untouched.
        assert_eq!(calibrate_skeleton_metrics_from_capsules(base, &[]), base);
        let bad = [RagdollCapsule {
            radius_m: f32::NAN,
            ..Default::default()
        }];
        assert_eq!(calibrate_skeleton_metrics_from_capsules(base, &bad), base);

        // Pelvis-centered RDR2 ped ragdoll capsules spanning z in [-0.90, +0.85] (height = 1.75m):
        // Simulate a heavy-belly, wide-hip ped with forward belly offset (+Y) & rear glute offset (-Y).
        let heavy_capsules = vec![
            // Feet/calves anchoring min_z = -0.90
            mk_capsule(0, [-0.10, 0.0, -0.72], [0.0, 0.0, 1.0], 0.05, 0.13),
            mk_capsule(1, [0.10, 0.0, -0.72], [0.0, 0.0, 1.0], 0.05, 0.13),
            // Head anchoring max_z = +0.85
            mk_capsule(2, [0.0, 0.0, 0.72], [0.0, 0.0, 1.0], 0.10, 0.03),
            // Pelvis (h_frac ≈ 0.51): shifted slightly rearward (-0.03 Y) -> posterior > anterior
            mk_capsule(3, [0.0, -0.03, 0.00], [1.0, 0.0, 0.0], 0.125, 0.10),
            // Belly (h_frac ≈ 0.62): protruding anteriorly (+0.05 Y) -> anterior > posterior
            mk_capsule(4, [0.0, 0.05, 0.19], [1.0, 0.0, 0.0], 0.145, 0.09),
            // Chest (h_frac ≈ 0.75): broad lateral chest
            mk_capsule(5, [0.0, 0.02, 0.41], [1.0, 0.0, 0.0], 0.130, 0.11),
            // Thighs (h_frac ≈ 0.36, |x| = 0.11): muscular 95mm radius
            mk_capsule(6, [-0.11, 0.0, -0.27], [0.0, 0.0, 1.0], 0.095, 0.14),
            mk_capsule(7, [0.11, 0.0, -0.27], [0.0, 0.0, 1.0], 0.095, 0.14),
            // Arms (h_frac ≈ 0.68, |x| = 0.24): 60mm radius
            mk_capsule(8, [-0.24, 0.0, 0.29], [0.0, 0.0, 1.0], 0.060, 0.12),
            mk_capsule(9, [0.24, 0.0, 0.29], [0.0, 0.0, 1.0], 0.060, 0.12),
        ];

        let calibrated = calibrate_skeleton_metrics_from_capsules(base, &heavy_capsules);
        assert_ne!(calibrated.hash, base.hash);
        // Belly protrudes forward: ant ≈ 195mm, post ≈ 95mm -> total ≈ 290mm
        assert_eq!(calibrated.belly_anterior_mm, 195);
        assert_eq!(calibrated.belly_posterior_mm, 95);
        assert_eq!(calibrated.belly_depth_mm, 290);
        assert_eq!(calibrated.waist_width_mm, 470);
        // Pelvis shifts rearward: post ≈ 155mm > ant ≈ 95mm
        assert_eq!(calibrated.pelvis_anterior_mm, 95);
        assert_eq!(calibrated.pelvis_posterior_mm, 155);
        assert_eq!(calibrated.pelvis_depth_mm, 250);
        assert_eq!(calibrated.hip_width_mm, 450);
        // Chest: ant ≈ 150mm, post ≈ 110mm, width ≈ 480mm
        assert_eq!(calibrated.chest_anterior_mm, 150);
        assert_eq!(calibrated.chest_posterior_mm, 110);
        assert_eq!(calibrated.chest_depth_mm, 260);
        assert_eq!(calibrated.chest_width_mm, 480);
        // Distinct limb radii measured directly from arm & thigh capsules
        assert_eq!(calibrated.arm_radius_mm, 60);
        assert_eq!(calibrated.thigh_radius_mm, 95);
        assert_eq!(calibrated.torso_depth_mm, 290);
        assert_eq!(calibrated.chest_anterior_mm % 5, 0);
        assert_eq!(calibrated.belly_anterior_mm % 5, 0);
    }

    #[test]
    fn shifted_and_sitting_capsules_preserve_true_depth_without_phantom_inflation() {
        let base = SkeletonMetrics::preset_average();
        let slim_standing = vec![
            mk_capsule(0, [-0.10, 0.0, -0.72], [0.0, 0.0, 1.0], 0.05, 0.13),
            mk_capsule(1, [0.10, 0.0, -0.72], [0.0, 0.0, 1.0], 0.05, 0.13),
            mk_capsule(2, [0.0, 0.0, 0.72], [0.0, 0.0, 1.0], 0.10, 0.03),
            mk_capsule(3, [0.0, 0.0, 0.00], [1.0, 0.0, 0.0], 0.105, 0.09),
            mk_capsule(4, [0.0, 0.0, 0.19], [1.0, 0.0, 0.0], 0.105, 0.08),
            mk_capsule(5, [0.0, 0.0, 0.41], [1.0, 0.0, 0.0], 0.110, 0.09),
            mk_capsule(6, [-0.10, 0.0, -0.27], [0.0, 0.0, 1.0], 0.08, 0.14),
            mk_capsule(7, [0.10, 0.0, -0.27], [0.0, 0.0, 1.0], 0.08, 0.14),
            mk_capsule(8, [-0.22, 0.0, 0.29], [0.0, 0.0, 1.0], 0.05, 0.12),
            mk_capsule(9, [0.22, 0.0, 0.29], [0.0, 0.0, 1.0], 0.05, 0.12),
        ];
        // Reproduces live RDR2 `fragCacheEntry::m_CurrentMatrices` shifted `+24 cm` in Y and `+6 cm`
        // in X inside `phInst` space: previously inflated `belly_depth_mm` from 210 mm to 375+ mm.
        let shifted: Vec<RagdollCapsule> = slim_standing
            .iter()
            .map(|c| {
                let mut sc = *c;
                sc.center_local[0] += 0.06;
                sc.center_local[1] += 0.24;
                sc
            })
            .collect();

        let cal_centered = calibrate_skeleton_metrics_from_capsules(base, &slim_standing);
        let cal_shifted = calibrate_skeleton_metrics_from_capsules(base, &shifted);
        assert_eq!(cal_shifted.chest_depth_mm, cal_centered.chest_depth_mm);
        assert_eq!(cal_shifted.belly_depth_mm, cal_centered.belly_depth_mm);
        assert_eq!(cal_shifted.pelvis_depth_mm, cal_centered.pelvis_depth_mm);
        assert_eq!(cal_shifted.chest_width_mm, cal_centered.chest_width_mm);
        assert_eq!(cal_shifted.waist_width_mm, cal_centered.waist_width_mm);
        assert_eq!(cal_shifted.hip_width_mm, cal_centered.hip_width_mm);
        assert!(
            cal_shifted.belly_depth_mm <= 220,
            "shifted slim ped must stay <= 220 mm, got {}",
            cal_shifted.belly_depth_mm
        );

        // Sitting NPC (collapsed vertical span ~1.05 m vs 1.78 m upright): preserve base untouched.
        let sitting: Vec<RagdollCapsule> = slim_standing
            .iter()
            .map(|c| {
                let mut sc = *c;
                sc.center_local[2] *= 0.55;
                sc.center_local[1] += 0.20;
                sc
            })
            .collect();
        assert_eq!(calibrate_skeleton_metrics_from_capsules(base, &sitting), base);

        // Crossed forearm in front of chest (`radius = 0.045 < 0.075`) + staggered hunched upper
        // spine capsules (`cy = -0.07` & `+0.07`): must NOT inflate `chest_depth_mm` to 385 mm!
        let mut hunched_crossed = slim_standing.clone();
        hunched_crossed.push(mk_capsule(10, [0.02, 0.22, 0.42], [1.0, 0.0, 0.0], 0.045, 0.12));
        hunched_crossed.push(mk_capsule(11, [0.0, -0.07, 0.36], [1.0, 0.0, 0.0], 0.110, 0.09));
        hunched_crossed.push(mk_capsule(12, [0.0, 0.07, 0.46], [1.0, 0.0, 0.0], 0.110, 0.09));
        let cal_hunched = calibrate_skeleton_metrics_from_capsules(base, &hunched_crossed);
        assert!(
            cal_hunched.chest_depth_mm <= 265,
            "crossed forearms and hunched spine must not inflate chest_depth_mm, got {}",
            cal_hunched.chest_depth_mm
        );
    }
}
