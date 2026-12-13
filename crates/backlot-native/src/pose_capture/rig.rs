//! Synchronized rig evidence for the Stage 1 right-hand tonic scene.
use super::{arg_f32, entity_arg, n, LiveBackendMode, ScrVector3, Win32Rage9Ops};
use crate::cr_skeleton::{CrSkeletonPassOrder, LiveRestBone, RageTransformV};
use crate::facial_map::ALL_FACIAL_SEMANTIC_ROLES as ROLES;
use crate::CachedLiveSkeleton;
use backlot_bridge::bones::{
    RAGE9_BIPED_V1_FINGER_BONES, SKEL_L_FOOT, SKEL_R_FOOT, SKEL_R_FOREARM, SKEL_R_HAND,
};
use backlot_bridge::pose_capture::{BoneNames, PoseQuery, RigBindings, RigSample};
use backlot_bridge::{resolve_bone_id, LimbSlot, PRE_EXPR_IK_CLIP_HASH, PRE_EXPR_IK_MASK_HASH};
use glam::{Quat, Vec3};

/// Match the Stage 2 elbow telemetry convention. A singular swing has no
/// measurable axial component, so it cannot stand in for zero twist.
fn elbow_deg(forearm: Quat, neutral: Quat, hand_local: Vec3) -> Option<f32> {
    if !hand_local.is_finite() || hand_local.length_squared() <= 1e-6 {
        return None;
    }
    let axis = hand_local.try_normalize()?;
    let twist = |q: Quat| {
        if !q.is_normalized() {
            return None;
        }
        let v = axis * axis.dot(q.xyz());
        let t = Quat::from_xyzw(v.x, v.y, v.z, q.w);
        (t.length_squared() > 1e-10).then(|| t.normalize())
    };
    let delta = twist(neutral)?.conjugate() * twist(forearm)?;
    let angle = 2.0 * axis.dot(delta.xyz()).abs().atan2(delta.w.abs());
    angle.is_finite().then(|| angle.to_degrees())
}

fn face_indices(
    skel: &CachedLiveSkeleton,
    names: &mut BoneNames,
    indices: &mut [u16; ROLES.len()],
) -> Option<usize> {
    let mut len = 0;
    for role in ROLES {
        if let Some(bone) = skel.bones_by_resolved_id.get(&resolve_bone_id(role)) {
            if bone.name.is_empty() || u32::from(bone.bone_index) >= skel.total_bones {
                return None;
            }
            names.push(&bone.name)?;
            if !indices[..len].contains(&bone.bone_index) {
                indices[len] = bone.bone_index;
                len += 1;
            }
        }
    }
    (len > 0).then_some(len)
}

fn face_scale(locals: &[RageTransformV]) -> Option<f32> {
    let mut max = 0.0_f32;
    for bone in locals {
        let scale = bone.scale_vec3();
        if !scale.is_finite() || scale.min_element() <= 0.0 {
            return None;
        }
        max = max.max((scale - Vec3::ONE).abs().max_element());
    }
    (!locals.is_empty()).then_some(max)
}

impl Win32Rage9Ops {
    /// Resolve the live handle again, using the same two skeleton paths as
    /// read_live_entity_skeleton_win32. Copy only the requested Local[N] slots.
    #[cfg(target_os = "windows")]
    #[allow(unsafe_code)]
    fn capture_locals(
        &self,
        ped: i32,
        cached: &CachedLiveSkeleton,
        indices: &[u16],
        out: &mut [RageTransformV],
    ) -> Option<()> {
        use crate::cr_skeleton::SkeletonTransformFormat;
        use core::{ffi::c_void, mem, ptr};
        let l = &self.skeleton_layout;
        let valid = |p: usize| (0x10000..=0x0000_7fff_ffff_ffff).contains(&p);
        let resolver = self.handle_to_entity_va as usize;
        if !self.gate_allows_native(n::GET_PED_BONE_COORDS)
            || !l.is_verified()
            || l.transform_format != SkeletonTransformFormat::TransformV48
            || !valid(resolver)
            || !(1..=2048).contains(&cached.total_bones)
            || indices.len() != out.len()
            || indices.iter().any(|&i| u32::from(i) >= cached.total_bones)
        {
            return None;
        }
        // SAFETY: All engine calls and raw copies stay inside the SEH boundary.
        // No guards or resources requiring Drop are created within the thunk.
        // No references into mutable game buffers escape it.
        crate::seh::try_seh(|| unsafe {
            let lookup = mem::transmute::<usize, unsafe extern "C" fn(i32) -> *mut c_void>(resolver);
            let entity = lookup(ped) as usize;
            if !valid(entity) || entity as u64 != cached.entity_ptr {
                return None;
            }
            let field = |base: usize, offset: usize| {
                let addr = base.checked_add(offset)?;
                if !valid(base) || !valid(addr) {
                    return None;
                }
                let p = ptr::read_unaligned(addr as *const usize);
                valid(p).then_some(p)
            };
            let vtable = field(entity, 0)?;
            let get_frag = mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> *mut c_void>(
                field(vtable, l.frag_inst_vtable_offset)?,
            );
            let frag = get_frag(entity as *mut c_void) as usize;
            let skel = field(frag, l.frag_cache_offset)
                .and_then(|c| field(c, l.frag_cache_skeleton_offset))
                .or_else(|| field(field(entity, l.entity_dyn_comp_offset)?, l.dyn_comp_skeleton_offset))?;
            if skel != cached.cr_skeleton_ptr {
                return None;
            }
            let count = skel.checked_add(l.skel_total_bones_offset)?;
            if !valid(count) || ptr::read_unaligned(count as *const u32) != cached.total_bones {
                return None;
            }
            let base = field(skel, l.skel_transforms_offset)?;
            for (&idx, dest) in indices.iter().zip(out) {
                let addr = base.checked_add(usize::from(idx) * mem::size_of::<RageTransformV>())?;
                if !valid(addr) {
                    return None;
                }
                *dest = ptr::read_unaligned(addr as *const RageTransformV);
            }
            Some(())
        }).ok()?
    }

    #[cfg(not(target_os = "windows"))]
    fn capture_locals(
        &self,
        _: i32,
        _: &CachedLiveSkeleton,
        _: &[u16],
        _: &mut [RageTransformV],
    ) -> Option<()> {
        None
    }

    fn lip_world(&self, ped: u64, bone: &LiveRestBone) -> Option<[f32; 3]> {
        let tag = u64::from(bone.engine_bone_id);
        if tag == 0
            || bone.bone_index == 0
            || self.call_native_readonly(n::GET_PED_BONE_INDEX, &[ped, tag])?[0] as i32
                != i32::from(bone.bone_index)
        {
            return None;
        }
        let slots = self.call_native_readonly(n::GET_PED_BONE_COORDS, &[ped, tag, 0, 0, 0])?;
        let v = crate::scripthook_rdr2::decode_vec3(slots);
        (v != [0.0; 3] && v.iter().all(|x| x.is_finite())).then_some(v)
    }

    fn terrain_z(&self, origin: [f32; 3], actors: [u32; 2]) -> Option<f32> {
        let [x, y, z] = origin;
        if !Vec3::from_array(origin).is_finite() {
            return None;
        }
        let handle =
            self.start_surface_ray(origin, [x, y, z - 2.0], entity_arg(actors[0])? as i32)?;
        let ground = if handle == 0 {
            // Retail 1491.50 can return zero before a result exists. Query
            // the same XY synchronously. Unwritten outputs are never evidence.
            let mut height = arg_f32(f32::NAN);
            let mut normal = ScrVector3::from_array([f32::NAN; 3]);
            let result = self.call_native_readonly(
                n::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD,
                &[
                    arg_f32(x),
                    arg_f32(y),
                    arg_f32(z),
                    (&raw mut height) as usize as u64,
                    (&raw mut normal) as usize as u64,
                ],
            )?;
            let normal = Vec3::from_array(normal.to_array()).try_normalize()?;
            if result[0] as u32 != 1 || normal.z <= 0.0 {
                return None;
            }
            f32::from_bits(height as u32)
        } else {
            // Do not mask a pending, missed, invalid or actor hit with a
            // second query. Only the first actor is excluded by the native.
            let hit = self.finish_surface_ray(handle, origin, None)?;
            if hit.hit_entity.is_some_and(|h| actors.contains(&h.raw))
                || hit.normal[2] <= 0.0
                || (x - hit.position[0]).abs() > 0.001
                || (y - hit.position[1]).abs() > 0.001
            {
                return None;
            }
            hit.position[2]
        };
        (0.0..=2.0).contains(&(z - ground)).then_some(ground)
    }

    fn terrain_error_mm(&self, q: &PoseQuery, heel_mm: u16) -> Option<f32> {
        let actors = [q.player.raw, q.target.raw];
        let mut worst = 0.0_f32;
        for id in [SKEL_L_FOOT, SKEL_R_FOOT] {
            let ankle = self.capture_bone(entity_arg(q.player.raw)?, id)?;
            let origin = [ankle[0], ankle[1], ankle[2] + 0.25];
            let ground = self.terrain_z(origin, actors)?;
            let error = (ankle[2] - ground) * 1000.0 - f32::from(heel_mm);
            worst = worst.max(error.abs());
        }
        Some(worst)
    }

    fn stage1_fingers(&self, q: &PoseQuery, player: &CachedLiveSkeleton, hand: u16) -> Option<u64> {
        let snapshot = self.skeleton_queue.acquire_snapshot();
        let frame = snapshot.frame();
        if frame.tick != q.tick {
            return None;
        }
        let actor = frame.actors.iter().find(|a| {
            a.actor == q.player
                && a.cr_skeleton_ptr == player.cr_skeleton_ptr
                && u32::from(a.expected_bone_count) == player.total_bones
        })?;
        let slot = LimbSlot::RightHand as usize;
        if actor.live_six_dof_effectors[slot].is_some() || actor.live_ik_pins[slot].is_some() {
            return None;
        }
        let mut finger_bit = [u8::MAX; 2048];
        for (bit, &(name, id)) in RAGE9_BIPED_V1_FINGER_BONES.iter().enumerate() {
            if let Some(b) = player
                .resolve_bone(id, &self.bone_map)
                .filter(|b| b.name == name)
            {
                *finger_bit.get_mut(usize::from(b.bone_index))? = bit as u8;
            }
        }
        let pre = Self::compute_pose_layer_id(PRE_EXPR_IK_CLIP_HASH, PRE_EXPR_IK_MASK_HASH);
        let mut hand_driven = false;
        let mut mask = 0_u64;
        for layer in &actor.resolved_layers {
            if !layer.weight.is_finite() || layer.weight <= 0.0 {
                continue;
            }
            for w in &layer.writes {
                if !w.weight.is_finite() || w.weight <= 0.0 || w.local_rotation.is_none() {
                    continue;
                }
                let bit = *finger_bit.get(usize::from(w.bone_index))?;
                if (w.bone_index == hand || bit != u8::MAX)
                    && !Quat::from_array(w.local_rotation?).is_normalized()
                {
                    return None;
                }
                if layer.layer_id == pre
                    && layer.pass == CrSkeletonPassOrder::PostAnimPreSkinning
                    && w.bone_index == hand
                {
                    hand_driven = true;
                }
                if bit != u8::MAX {
                    mask |= 1_u64 << bit;
                }
            }
        }
        hand_driven.then_some(mask)
    }

    pub(crate) fn read_capture_rig(
        &self,
        query: &PoseQuery,
        bindings: &mut RigBindings,
    ) -> Option<RigSample> {
        if self.mode == LiveBackendMode::StubFallback
            || query.tick != self.last_trace_tick
            || query.player.raw == query.target.raw
            || query.tick == 0
        {
            return None;
        }
        let player_id = entity_arg(query.player.raw)? as i32;
        let target_id = entity_arg(query.target.raw)? as i32;
        let player = self.live_skeleton_cache.get(&player_id)?;
        let target = self.live_skeleton_cache.get(&target_id)?;
        if player.cr_skeleton_ptr == target.cr_skeleton_ptr
            || [player, target].iter().any(|s| {
                s.skeleton_sig_hash == 0
                    || s.cached_at_tick > query.tick
                    || query.tick - s.cached_at_tick >= 30
            })
        {
            return None;
        }
        let hand = player.resolve_bone(SKEL_R_HAND, &self.bone_map)?;
        let forearm = player.resolve_bone(SKEL_R_FOREARM, &self.bone_map)?;
        let active_finger_mask = self.stage1_fingers(query, player, hand.bone_index)?;
        let mut arm = [RageTransformV::IDENTITY; 2];
        self.capture_locals(
            player_id,
            player,
            &[forearm.bone_index, hand.bone_index],
            &mut arm,
        )?;
        let observed_elbow_twist_deg = elbow_deg(
            Quat::from_array(arm[0].rotation),
            Quat::from_array(forearm.retarget_rest_local_rot),
            arm[1].translation_vec3(),
        )?;

        let mut evidence = RigBindings {
            player: BoneNames::default(),
            target: BoneNames::default(),
            player_signature: player.skeleton_sig_hash,
            target_signature: target.skeleton_sig_hash,
            has_forearm_roll_helper: ["RB_R_ForeArmRoll", "RB_R_ForearmRoll"]
                .iter()
                .any(|&name| {
                    player
                        .bones_by_resolved_id
                        .get(&resolve_bone_id(name))
                        .is_some_and(|b| b.name == name)
                }),
        };
        let mut indices = [0_u16; ROLES.len()];
        face_indices(player, &mut evidence.player, &mut indices)?;
        let count = face_indices(target, &mut evidence.target, &mut indices)?;
        let mut face = [RageTransformV::IDENTITY; ROLES.len()];
        self.capture_locals(target_id, target, &indices[..count], &mut face[..count])?;
        let facial_max_scale_deviation = face_scale(&face[..count])?;
        let lip = |role: &str| {
            let bone = target.bones_by_resolved_id.get(&resolve_bone_id(role))?;
            self.lip_world(target_id as u64, bone)
        };
        let lip_upper_world_m = lip("@role:face.lip_upper")?;
        let lip_lower_world_m = lip("@role:face.lip_lower")?;
        if lip_upper_world_m == lip_lower_world_m {
            return None;
        }
        let terrain_clearance_error_mm =
            self.terrain_error_mm(query, player.calibrated_heel_mm?)?;
        *bindings = evidence;
        Some(RigSample {
            tick: query.tick,
            lip_upper_world_m,
            lip_lower_world_m,
            active_finger_mask,
            facial_max_scale_deviation,
            terrain_clearance_error_mm,
            observed_elbow_twist_deg,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(unsafe_code)]
    fn terrain_only_uses_measured_ground_for_a_zero_handle() {
        use crate::{LiveNativeHandlerTable, ScrNativeCallContext};

        // Select fixtures by X so no shared state crosses tests or ticks.
        unsafe extern "C" fn start(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let x = f32::from_bits(c.arg_u64(0).unwrap() as u32);
            c.set_result_u64(if x < 10.0 { 0 } else { x as u64 });
        }
        unsafe extern "C" fn ground(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let x = f32::from_bits(c.arg_u64(0).unwrap() as u32);
            if c.arg_u64(1) != Some(arg_f32(5.0)) || c.arg_u64(2) != Some(arg_f32(4.0)) {
                return;
            }
            let height = c.arg_u64(3).unwrap() as *mut f32;
            let normal = c.arg_u64(4).unwrap() as *mut ScrVector3;
            if x != 2.0 {
                *height = match x as i32 {
                    3 => 4.01,
                    4 => 1.99,
                    5 => f32::INFINITY,
                    _ => 3.75,
                };
            }
            if x != 6.0 {
                *normal = ScrVector3::from_array(match x as i32 {
                    7 => [0.0, 0.0, -1.0],
                    8 => [f32::NAN, 0.0, 1.0],
                    9 => [0.0; 3],
                    _ => [0.6, 0.0, 0.8],
                });
            }
            c.set_result_u64(u64::from(x != 1.0));
        }
        unsafe extern "C" fn result(ctx: *mut ScrNativeCallContext) {
            let c = &mut *ctx;
            let handle = c.arg_u64(0).unwrap();
            let x = if handle == 15 { 15.1 } else { handle as f32 };
            *(c.arg_u64(1).unwrap() as *mut u64) = u64::from(handle != 11);
            *(c.arg_u64(2).unwrap() as *mut ScrVector3) = ScrVector3::from_array([x, 5.0, 3.5]);
            if handle != 12 {
                *(c.arg_u64(3).unwrap() as *mut ScrVector3) =
                    ScrVector3::from_array([0.0, 0.0, 1.0]);
            }
            if handle != 17 {
                *(c.arg_u64(4).unwrap() as *mut u64) =
                    if matches!(handle, 13 | 14) { handle } else { 0 };
            }
            c.set_result_u64(if handle == 10 { 1 } else { 2 });
        }
        let mut table = LiveNativeHandlerTable::new();
        table.register(n::GET_GROUND_Z_AND_NORMAL_FOR_3D_COORD, ground);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        let actors = [13, 14];
        // Failure to dispatch is different from a returned zero handle.
        assert_eq!(ops.terrain_z([0.0, 5.0, 4.0], actors), None);
        ops.direct_natives
            .register(n::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE, start);
        ops.direct_natives
            .register(n::GET_SHAPE_TEST_RESULT, result);
        assert_eq!(ops.terrain_z([0.0, 5.0, 4.0], actors), Some(3.75));
        for x in 1..=15 {
            assert_eq!(
                ops.terrain_z([x as f32, 5.0, 4.0], actors),
                None,
                "fixture {x}"
            );
        }
        assert_eq!(ops.terrain_z([16.0, 5.0, 4.0], actors), Some(3.5));
        assert_eq!(ops.terrain_z([17.0, 5.0, 4.0], actors), None);
        assert_eq!(ops.terrain_z([f32::NAN, 5.0, 4.0], actors), None);
    }

    #[test]
    fn elbow_is_neutral_relative_and_fails_on_missing_axis() {
        let neutral = Quat::from_rotation_x(170_f32.to_radians());
        let live = Quat::from_rotation_x(-160_f32.to_radians());
        assert!((elbow_deg(live, neutral, Vec3::X).unwrap() - 30.0).abs() < 1e-4);
        assert_eq!(
            elbow_deg(-live, neutral, Vec3::X),
            elbow_deg(live, neutral, Vec3::X)
        );
        assert!(elbow_deg(live, neutral, Vec3::ZERO).is_none());
        assert!(elbow_deg(
            Quat::from_rotation_y(core::f32::consts::PI),
            neutral,
            Vec3::X
        )
        .is_none());
        assert!(elbow_deg(Quat::NAN, neutral, Vec3::X).is_none());
    }

    #[test]
    fn face_scale_checks_all_local_xyz_components() {
        let mut face = [RageTransformV::IDENTITY; 2];
        assert_eq!(face_scale(&face), Some(0.0));
        face[1].scale[2] = 0.75;
        assert_eq!(face_scale(&face), Some(0.25));
        face[0].scale[1] = f32::NAN;
        assert!(face_scale(&face).is_none());
        assert!(face_scale(&[]).is_none());
    }
}
