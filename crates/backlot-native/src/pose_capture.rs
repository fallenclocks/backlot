//! Opt-in post-command reads. All game calls use the gated SEH path.
mod rig;
use super::{CanonicalBoneId, LiveBackendMode, ScrVector3, Win32Rage9Ops};
use crate::rdr2_natives as n;
use crate::scripthook_rdr2::{arg_f32, decode_vec3};
use backlot_bridge::pose_capture::{ObservedBox, ObservedPose, PoseQuery};
use backlot_bridge::TransformPod;
use glam::{Mat3, Quat, Vec3};

fn entity_arg(raw: u32) -> Option<u64> {
    (raw != 0 && raw <= i32::MAX as u32).then_some(u64::from(raw))
}

impl Win32Rage9Ops {
    fn capture_scalar(&self, hash: u64, entity: u64) -> Option<u32> {
        Some(self.call_native_readonly(hash, &[entity])?[0] as u32)
    }

    fn capture_object_model(&self, object: u64, parent: u32) -> Option<u32> {
        if self.capture_scalar(n::DOES_ENTITY_EXIST, object)? != 1
            || self.capture_scalar(n::IS_ENTITY_AN_OBJECT, object)? != 1
            || self.capture_scalar(n::IS_ENTITY_ATTACHED, object)? != u32::from(parent != 0)
            || self.capture_scalar(n::GET_ENTITY_ATTACHED_TO, object)? != parent
        {
            return None;
        }
        self.capture_scalar(n::GET_ENTITY_MODEL, object)
            .filter(|&model| model != 0)
    }

    fn capture_object_frame(&self, object: u64) -> Option<(Vec3, Quat)> {
        let point = |p: Vec3| {
            let slots = self.call_native_readonly(
                n::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS,
                &[object, arg_f32(p.x), arg_f32(p.y), arg_f32(p.z)],
            )?;
            let world = Vec3::from_array(decode_vec3(slots));
            world.is_finite().then_some(world)
        };
        let origin = point(Vec3::ZERO)?;
        let x = point(Vec3::X)? - origin;
        let y = point(Vec3::Y)? - origin;
        let z = point(Vec3::Z)? - origin;
        // Allow submillimeter cancellation in f32 world coordinates. Reject
        // scaled, skewed and reflected frames before removing roundoff.
        let basis = Mat3::from_cols(x, y, z);
        if !(basis.transpose() * basis).abs_diff_eq(Mat3::IDENTITY, 0.002)
            || basis.determinant() <= 0.0
        {
            return None;
        }
        let x = x.try_normalize()?;
        let z = x.cross(y).try_normalize()?;
        let rotation = Quat::from_mat3(&Mat3::from_cols(x, z.cross(x), z));
        rotation.is_normalized().then_some((origin, rotation))
    }

    fn capture_bone(&self, ped: u64, bone: u16) -> Option<[f32; 3]> {
        if bone == 0
            || !self.bone_map.contains_canonical(bone)
            || self.capture_scalar(n::DOES_ENTITY_EXIST, ped)? != 1
            || self.capture_scalar(n::IS_ENTITY_A_PED, ped)? != 1
        {
            return None;
        }
        let tag = u64::from(self.bone_map.to_engine(CanonicalBoneId(bone)).0);
        if tag == 0 {
            return None;
        }
        let index = self.call_native_readonly(n::GET_PED_BONE_INDEX, &[ped, tag])?[0] as i32;
        if !(1..=i32::from(i16::MAX)).contains(&index) {
            return None;
        }
        // GET_PED_BONE_COORDS takes the engine tag, not the skeleton index.
        let world =
            decode_vec3(self.call_native_readonly(n::GET_PED_BONE_COORDS, &[ped, tag, 0, 0, 0])?);
        (world != [0.0; 3] && world.iter().all(|v| v.is_finite())).then_some(world)
    }

    pub(super) fn read_capture_pose(&self, query: &PoseQuery) -> Option<ObservedPose> {
        if self.mode == LiveBackendMode::StubFallback
            || query.tick != self.last_trace_tick
            || query.scene_id == 0
            || query.prop_hash == 0
            || query.player.gen == 0
            || query.target.gen == 0
            || query.player.raw == query.target.raw
        {
            return None;
        }
        let player = entity_arg(query.player.raw)?;
        let target = entity_arg(query.target.raw)?;
        let prop =
            self.attached_live_props
                .get(&(query.player, query.scene_id, query.prop_hash))?;
        let prop_raw = u32::try_from(prop.object_handle).ok()?;
        let object = entity_arg(prop_raw)?;
        if object == player
            || object == target
            || prop.attached_seq == 0
            || prop.model_joaat == 0
            || prop.model_joaat != query.model_hash
            || prop.prop_hash != query.prop_hash
            || self.call_native_readonly(n::PLAYER_PED_ID, &[])?[0] as u32 != query.player.raw
            || self.capture_object_model(object, query.player.raw)? != query.model_hash
        {
            return None;
        }
        let socket_bone = prop.attached_socket_bone_id;
        let socket_world_m = self.capture_bone(player, socket_bone)?;
        let target_world_m = self.capture_bone(target, query.target_bone)?;
        let (origin, rotation) = self.capture_object_frame(object)?;
        Some(ObservedPose {
            query: *query,
            prop_raw,
            attachment_seq: prop.attached_seq,
            world_from_prop: TransformPod::from_glam(origin, rotation),
            socket_bone,
            socket_world_m,
            target_world_m,
        })
    }

    pub(super) fn read_fixed_box(&self, raw: u32) -> Option<ObservedBox> {
        if self.mode == LiveBackendMode::StubFallback {
            return None;
        }
        let object = entity_arg(raw)?;
        let model_hash = self.capture_object_model(object, 0)?;
        // Poison both outputs so partially written bounds cannot look valid.
        let mut min = ScrVector3::from_array([f32::NAN; 3]);
        let mut max = min;
        self.call_native_readonly(
            n::GET_MODEL_DIMENSIONS,
            &[
                u64::from(model_hash),
                (&raw mut min) as usize as u64,
                (&raw mut max) as usize as u64,
            ],
        )?;
        let min = Vec3::from_array(min.to_array());
        let max = Vec3::from_array(max.to_array());
        let extent = max - min;
        if !extent.is_finite()
            || extent.min_element() <= 0.0
            || !(1e-4..50.0).contains(&(extent.x + extent.y + extent.z))
        {
            return None;
        }
        let (origin, rotation) = self.capture_object_frame(object)?;
        let center = origin + rotation * ((min + max) * 0.5);
        center.is_finite().then_some(ObservedBox {
            tick: self.last_trace_tick,
            raw,
            model_hash,
            center_world: center.to_array(),
            half_extents: (extent * 0.5).to_array(),
            rotation: rotation.to_array(),
        })
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;
    use crate::{
        AttachedLiveProp, LiveNativeHandlerTable, Rage9Bridge, Rage9NativeOps, ScrNativeCallContext,
    };
    use backlot_bridge::bones::{PH_R_HAND, SKEL_HEAD, SKEL_R_HAND};
    use backlot_bridge::{EntityHandle, GameBridge};

    // The direct adapter supplies a valid call context and stack outputs.
    unsafe extern "C" fn one(ctx: *mut ScrNativeCallContext) {
        (*ctx).set_result_u64(1);
    }

    unsafe extern "C" fn zero(ctx: *mut ScrNativeCallContext) {
        (*ctx).set_result_u64(0);
    }

    unsafe extern "C" fn attached(ctx: *mut ScrNativeCallContext) {
        let c = &mut *ctx;
        c.set_result_u64(u64::from(c.arg_u64(0) == Some(3)));
    }

    unsafe extern "C" fn bone(ctx: *mut ScrNativeCallContext) {
        let c = &mut *ctx;
        let x = match (c.arg_u64(0), c.arg_u64(1)) {
            (Some(1), _) => 8.0_f32,
            (Some(2), Some(21030)) => 9.0,
            _ => f32::NAN,
        };
        c.result_storage[0] = u64::from(x.to_bits());
    }

    unsafe extern "C" fn offset(ctx: *mut ScrNativeCallContext) {
        let c = &mut *ctx;
        let arg = |i| f32::from_bits(c.arg_u64(i).unwrap_or_default() as u32);
        // Quarter turn around Z, translated to (10,20,30).
        let point = [10.0 - arg(2), 20.0 + arg(1), 30.0 + arg(3)];
        for (slot, value) in c.result_storage.iter_mut().zip(point) {
            *slot = u64::from(value.to_bits());
        }
    }

    unsafe extern "C" fn bounds(ctx: *mut ScrNativeCallContext) {
        let c = &*ctx;
        if let (Some(min), Some(max)) = (c.arg_u64(1), c.arg_u64(2)) {
            *(min as *mut ScrVector3) = ScrVector3::from_array([0.0, -2.0, -3.0]);
            *(max as *mut ScrVector3) = ScrVector3::from_array([2.0, 2.0, 3.0]);
        }
    }

    fn fixture() -> (Win32Rage9Ops, PoseQuery) {
        let mut table = LiveNativeHandlerTable::new();
        for hash in [
            n::PLAYER_PED_ID,
            n::DOES_ENTITY_EXIST,
            n::GET_ENTITY_MODEL,
            n::IS_ENTITY_AN_OBJECT,
            n::IS_ENTITY_A_PED,
            n::GET_PED_BONE_INDEX,
        ] {
            table.register(hash, one);
        }
        table.register(n::IS_ENTITY_ATTACHED, attached);
        table.register(n::GET_ENTITY_ATTACHED_TO, attached);
        table.register(n::GET_PED_BONE_COORDS, bone);
        table.register(n::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS, offset);
        table.register(n::GET_MODEL_DIMENSIONS, bounds);
        let mut ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        let query = PoseQuery {
            tick: 7,
            scene_id: 8,
            player: EntityHandle::new(1, 2),
            target: EntityHandle::new(2, 3),
            prop_hash: 9,
            model_hash: 1,
            target_bone: SKEL_HEAD,
        };
        ops.last_trace_tick = query.tick;
        ops.attached_live_props.insert(
            (query.player, query.scene_id, query.prop_hash),
            AttachedLiveProp {
                object_handle: 3,
                model_joaat: 1,
                prop_hash: query.prop_hash,
                bone_id: SKEL_R_HAND,
                attached_socket_bone_id: PH_R_HAND,
                bounds_half_extents: None,
                bounds_min_max: None,
                attached_seq: 4,
                offset_local: [f32::NAN; 3],
                rotation_local_euler_deg: [f32::NAN; 3],
            },
        );
        (ops, query)
    }

    #[test]
    fn capture_reads_actual_frame_socket_and_rotated_box_pivot() {
        let (ops, query) = fixture();
        let mut bridge = Rage9Bridge::new(ops);
        bridge.strict_fiber_guard = false;
        assert!(bridge.observe_capture_pose(&query).is_none());
        for actor in [query.player, query.target] {
            bridge.known_generations.insert(actor.raw, actor.gen);
        }
        let pose = bridge.observe_capture_pose(&query).unwrap();
        assert_eq!((pose.prop_raw, pose.attachment_seq), (3, 4));
        assert_eq!(pose.socket_bone, PH_R_HAND);
        assert_eq!(pose.socket_world_m, [8.0, 0.0, 0.0]);
        assert_eq!(pose.target_world_m, [9.0, 0.0, 0.0]);
        assert_eq!(pose.world_from_prop.position, [10.0, 20.0, 30.0]);
        let box_read = bridge.observe_fixed_box(4).unwrap();
        assert_eq!(
            (box_read.tick, box_read.raw, box_read.model_hash),
            (7, 4, 1)
        );
        assert_eq!(box_read.rotation, pose.world_from_prop.rotation);
        assert_eq!(box_read.half_extents, [1.0, 2.0, 3.0]);
        assert!(
            Vec3::from_array(box_read.center_world).abs_diff_eq(Vec3::new(10.0, 21.0, 30.0), 1e-5)
        );
        assert!(bridge.observe_fixed_box(3).is_none());
        bridge.strict_fiber_guard = true;
        bridge.fiber_thread = None;
        assert!(bridge.observe_fixed_box(4).is_none());
        assert!(bridge.observe_capture_pose(&query).is_none());
    }

    #[test]
    fn capture_rejects_stale_identity_and_bad_or_missing_reads() {
        let (mut ops, q) = fixture();
        for invalid in [
            PoseQuery { tick: 8, ..q },
            PoseQuery { scene_id: 9, ..q },
            PoseQuery { model_hash: 2, ..q },
            PoseQuery {
                target: EntityHandle::new(u32::MAX, 1),
                ..q
            },
            PoseQuery {
                target_bone: 0,
                ..q
            },
        ] {
            assert!(ops.observe_capture_pose(&invalid).is_none());
        }
        for raw in [0, u32::MAX] {
            assert!(ops.observe_fixed_box(raw).is_none());
        }
        for hash in [
            n::GET_ENTITY_ATTACHED_TO,
            n::GET_PED_BONE_INDEX,
            n::GET_PED_BONE_COORDS,
            n::DOES_ENTITY_EXIST,
            n::GET_ENTITY_MODEL,
            n::GET_OFFSET_FROM_ENTITY_IN_WORLD_COORDS,
        ] {
            let (mut bad, _) = fixture();
            bad.direct_natives.register(hash, zero);
            assert!(bad.observe_capture_pose(&q).is_none(), "{hash:#x}");
        }
        ops.direct_natives.register(n::GET_MODEL_DIMENSIONS, zero);
        assert!(ops.observe_fixed_box(4).is_none());
        ops.direct_natives = LiveNativeHandlerTable::new();
        assert!(ops.observe_capture_pose(&q).is_none());
        assert!(ops.observe_fixed_box(4).is_none());
    }
}
