use core::f32::consts::PI;

use backlot_bridge::TransformPod;
use glam::{EulerRot, Quat, Vec3};

/// Rotate a local entity orientation between RAGE (`+Y` forward, `+X` right, Z-up RH)
/// and Backlot/Blender (`-Y` forward, `+X` left, Z-up RH) around `+Z` by `180°`.
#[inline]
pub fn rage_to_backlot_transform(tf: TransformPod) -> TransformPod {
    let q_rage = tf.rotation_quat();
    let q_backlot = (q_rage * Quat::from_rotation_z(PI)).normalize();
    TransformPod::from_glam(tf.position_vec3(), q_backlot)
}

/// Inverse of [`rage_to_backlot_transform`] (involutive `R_z(π)` basis flip).
#[inline]
pub fn backlot_to_rage_transform(tf: TransformPod) -> TransformPod {
    let q_backlot = tf.rotation_quat();
    let q_rage = (q_backlot * Quat::from_rotation_z(PI)).normalize();
    TransformPod::from_glam(tf.position_vec3(), q_rage)
}

/// Convert a Backlot heading (`0 rad = -Y`, CCW around `+Z`) into a RAGE heading (`0° = +Y`, `[0, 360)`).
#[inline]
pub fn backlot_heading_rad_to_rage_deg(heading_rad: f32) -> f32 {
    if !heading_rad.is_finite() {
        return 180.0;
    }
    (heading_rad + PI).to_degrees().rem_euclid(360.0)
}

/// Convert a RAGE heading (`0° = +Y`, CCW around `+Z`) into a Backlot heading (`0 rad = -Y`, `[-π, π]`).
#[inline]
pub fn rage_heading_deg_to_backlot_rad(heading_deg: f32) -> f32 {
    if !heading_deg.is_finite() {
        return 0.0;
    }
    let mut rad = heading_deg.to_radians() - PI;
    while rad > PI {
        rad -= 2.0 * PI;
    }
    while rad < -PI {
        rad += 2.0 * PI;
    }
    rad
}

/// Convert Backlot `EulerRot::XYZ` degrees (used in `contact_driver` / `AttachProp`) into
/// RAGE `rotationOrder = 2` (`YXZ`) Euler degrees (`Z * X * Y` in glam column-vector convention).
#[inline]
pub fn euler_xyz_deg_to_rage_yxz_deg(xyz_deg: [f32; 3]) -> [f32; 3] {
    let q = Quat::from_euler(
        EulerRot::XYZ,
        xyz_deg[0].to_radians(),
        xyz_deg[1].to_radians(),
        xyz_deg[2].to_radians(),
    );
    let (yaw_z, pitch_x, roll_y) = q.to_euler(EulerRot::ZXY);
    [
        pitch_x.to_degrees(),
        roll_y.to_degrees(),
        yaw_z.to_degrees(),
    ]
}

/// Inverse of [`euler_xyz_deg_to_rage_yxz_deg`]: convert RAGE `rotationOrder = 2` (`YXZ`) degrees
/// into Backlot `EulerRot::XYZ` degrees.
#[inline]
pub fn rage_yxz_deg_to_euler_xyz_deg(yxz_deg: [f32; 3]) -> [f32; 3] {
    let q = Quat::from_euler(
        EulerRot::ZXY,
        yxz_deg[2].to_radians(),
        yxz_deg[0].to_radians(),
        yxz_deg[1].to_radians(),
    );
    let (x, y, z) = q.to_euler(EulerRot::XYZ);
    [x.to_degrees(), y.to_degrees(), z.to_degrees()]
}

/// Convert RAGE `GET_ENTITY_COORDS` waist/capsule center into ground-level `SKEL_ROOT` coordinates.
#[inline]
pub const fn rage_entity_coords_to_ground_root(
    entity_origin: [f32; 3],
    capsule_half_height_m: f32,
) -> [f32; 3] {
    [
        entity_origin[0],
        entity_origin[1],
        entity_origin[2] - capsule_half_height_m,
    ]
}

/// Convert Backlot ground-level `SKEL_ROOT` coordinates into RAGE capsule-center entity coordinates
/// (needed when calling `SET_ENTITY_COORDS_NO_OFFSET` instead of the +1 m `SET_ENTITY_COORDS` trap).
#[inline]
pub const fn ground_root_to_rage_entity_coords(
    ground_root: [f32; 3],
    capsule_half_height_m: f32,
) -> [f32; 3] {
    [
        ground_root[0],
        ground_root[1],
        ground_root[2] + capsule_half_height_m,
    ]
}

// ---------------------------------------------------------------------------------------------
// Bijective prop-attachment basis contract (ADR `ARCHITECTURE_V2_ALGORITHMS.md` Section 2.3).
// ---------------------------------------------------------------------------------------------

#[inline]
fn finite_or_zero3(v: [f32; 3]) -> Vec3 {
    Vec3::new(
        if v[0].is_finite() { v[0] } else { 0.0 },
        if v[1].is_finite() { v[1] } else { 0.0 },
        if v[2].is_finite() { v[2] } else { 0.0 },
    )
}

#[inline]
fn sanitize_quat(q: Quat) -> Quat {
    if q.is_finite() && q.length_squared() > 1e-10 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Build the RAGE `rotationOrder = 2` (`YXZ`, `Z * X * Y` in glam column-vector convention)
/// quaternion from `[pitch_x, roll_y, yaw_z]` degrees (same convention as
/// [`euler_xyz_deg_to_rage_yxz_deg`] / `ATTACH_ENTITY_TO_ENTITY`).
#[inline]
pub fn rage_yxz_deg_to_quat(yxz_deg: [f32; 3]) -> Quat {
    let d = finite_or_zero3(yxz_deg);
    Quat::from_euler(
        EulerRot::ZXY,
        d.z.to_radians(),
        d.x.to_radians(),
        d.y.to_radians(),
    )
    .normalize()
}

/// Inverse of [`rage_yxz_deg_to_quat`]: decompose a quaternion into RAGE `rotationOrder = 2`
/// `[pitch_x, roll_y, yaw_z]` degrees.
#[inline]
pub fn quat_to_rage_yxz_deg(q: Quat) -> [f32; 3] {
    let (yaw_z, pitch_x, roll_y) = sanitize_quat(q).to_euler(EulerRot::ZXY);
    [
        pitch_x.to_degrees(),
        roll_y.to_degrees(),
        yaw_z.to_degrees(),
    ]
}

/// Backlot canonical `EulerRot::XYZ` degrees -> quaternion (sanitized).
#[inline]
pub fn canonical_xyz_deg_to_quat(xyz_deg: [f32; 3]) -> Quat {
    let d = finite_or_zero3(xyz_deg);
    Quat::from_euler(
        EulerRot::XYZ,
        d.x.to_radians(),
        d.y.to_radians(),
        d.z.to_radians(),
    )
    .normalize()
}

/// Quaternion -> Backlot canonical `EulerRot::XYZ` degrees.
#[inline]
pub fn quat_to_canonical_xyz_deg(q: Quat) -> [f32; 3] {
    let (x, y, z) = sanitize_quat(q).to_euler(EulerRot::XYZ);
    [x.to_degrees(), y.to_degrees(), z.to_degrees()]
}

/// `Q_canon_to_eng[B] = Q_live_retarget_obj[B]^-1 * R_z(pi)`: maps a vector/rotation expressed in
/// bone `B`'s canonical (virtual T-pose, `-Y` forward) frame into `B`'s live RAGE engine-local frame.
#[inline]
pub fn canonical_bone_frame_to_engine_local_rot(bone_live_retarget_obj_rot: [f32; 4]) -> Quat {
    let lr = sanitize_quat(Quat::from_array(bone_live_retarget_obj_rot));
    (lr.conjugate() * Quat::from_rotation_z(PI)).normalize()
}

/// Convert a canonical prop attachment (`offset_canon` metres + `rot_canon_xyz_deg` Backlot XYZ
/// degrees, both expressed in bone `B`'s canonical frame and positioning the prop's bounding-box
/// **centroid**) into RAGE `ATTACH_ENTITY_TO_ENTITY` engine-local `(offset, YXZ rotation degrees)`
/// relative to `B`'s live engine frame (ADR Section 2.3):
///
/// - `Q_canon_to_eng = Q_live_retarget_obj[B]^-1 * R_z(pi)`
/// - `Q_eng = Q_canon_to_eng * Q_canon`
/// - `t_eng = Q_canon_to_eng * t_canon - Q_eng * p_pivot` with `p_pivot = 0.5 * (min + max)` from
///   `GET_MODEL_DIMENSIONS` (pass `None` for model-origin-anchored offsets).
///
/// `bone_live_retarget_obj_rot` is the bone's virtual T-pose rest frame pre-aligned into live
/// RAGE entity object space (`CachedLiveSkeleton::canonical_bone_indices` third element).
pub fn canonical_prop_attach_to_engine_local(
    offset_canon: [f32; 3],
    rot_canon_xyz_deg: [f32; 3],
    bone_live_retarget_obj_rot: [f32; 4],
    prop_pivot_offset_local: Option<[f32; 3]>,
) -> ([f32; 3], [f32; 3]) {
    let q_c2e = canonical_bone_frame_to_engine_local_rot(bone_live_retarget_obj_rot);
    let q_canon = canonical_xyz_deg_to_quat(rot_canon_xyz_deg);
    let q_eng = (q_c2e * q_canon).normalize();
    let pivot = prop_pivot_offset_local.map_or(Vec3::ZERO, finite_or_zero3);
    let t_eng = q_c2e.mul_vec3(finite_or_zero3(offset_canon)) - q_eng.mul_vec3(pivot);
    let t_eng = if t_eng.is_finite() { t_eng } else { Vec3::ZERO };
    (t_eng.to_array(), quat_to_rage_yxz_deg(q_eng))
}

/// Exact model of RAGE `ATTACH_ENTITY_TO_ENTITY(..., rotationOrder = 2, ...)`: compose the
/// attached object's world origin & orientation from the parent bone's live world transform.
pub fn engine_prop_attach_to_world(
    bone_world_pos: Vec3,
    bone_world_rot_rage: Quat,
    engine_offset_local: [f32; 3],
    engine_rot_yxz_deg: [f32; 3],
) -> (Vec3, Quat) {
    let bone_q = sanitize_quat(bone_world_rot_rage);
    let q_off = rage_yxz_deg_to_quat(engine_rot_yxz_deg);
    let pos = bone_world_pos + bone_q.mul_vec3(finite_or_zero3(engine_offset_local));
    (pos, (bone_q * q_off).normalize())
}

/// Re-express a canonical prop attachment authored relative to the hand bone (`SKEL_{R,L}_Hand`)
/// into the canonical frame of a rigid child socket (`PH_{R,L}_Hand`) located at
/// `socket_from_hand_canon` with orientation `socket_rot_in_hand_canon` (both in the hand's
/// canonical frame). Returns `(offset_in_socket, rot_in_socket_xyz_deg)`.
pub fn retarget_prop_offset_between_hand_and_socket(
    offset_in_hand: [f32; 3],
    rot_in_hand_deg: [f32; 3],
    socket_from_hand_canon: [f32; 3],
    socket_rot_in_hand_canon: Quat,
) -> ([f32; 3], [f32; 3]) {
    let s = sanitize_quat(socket_rot_in_hand_canon);
    let s_inv = s.conjugate();
    let off = s_inv.mul_vec3(finite_or_zero3(offset_in_hand) - finite_or_zero3(socket_from_hand_canon));
    let rot = (s_inv * canonical_xyz_deg_to_quat(rot_in_hand_deg)).normalize();
    (
        if off.is_finite() { off.to_array() } else { [0.0; 3] },
        quat_to_canonical_xyz_deg(rot),
    )
}

/// Canonical pose `(position, rotation)` of a rigid child socket (e.g. `PH_R_Hand`) in its parent
/// bone's (e.g. `SKEL_R_Hand`) canonical frame, derived purely from rest data:
///
/// - `p = R_z(pi)^-1 * Q_live_retarget_obj[parent] * socket.default_pos`
/// - `q = R_z(pi)^-1 * Q_live_retarget_obj[parent] * socket.default_rot * Q_live_retarget_obj[socket]^-1 * R_z(pi)`
///
/// (`q == I` whenever the socket's virtual frame inherits its parent's, i.e. on all retail rigs).
pub fn canonical_socket_pose_in_parent(
    parent_live_retarget_obj_rot: [f32; 4],
    socket_live_retarget_obj_rot: [f32; 4],
    socket_default_pos: [f32; 3],
    socket_default_rot: [f32; 4],
) -> (Vec3, Quat) {
    let rz = Quat::from_rotation_z(PI);
    let lr_p = sanitize_quat(Quat::from_array(parent_live_retarget_obj_rot));
    let lr_s = sanitize_quat(Quat::from_array(socket_live_retarget_obj_rot));
    let d_s = sanitize_quat(Quat::from_array(socket_default_rot));
    let p = (rz.conjugate() * lr_p).mul_vec3(finite_or_zero3(socket_default_pos));
    let q = (rz.conjugate() * lr_p * d_s * lr_s.conjugate() * rz).normalize();
    (if p.is_finite() { p } else { Vec3::ZERO }, q)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cr_skeleton_hook::live_object_rot_to_canonical_world_rot;

    /// Canonical-space ground truth for a prop's tip: centroid at `bone + C * t_canon`, oriented
    /// `C * R_canon`, tip at `centroid + (C * R_canon) * (tip_local - pivot)`.
    fn canonical_prop_tip_world(
        bone_world_pos: Vec3,
        bone_canon_world_rot: Quat,
        offset_canon: [f32; 3],
        rot_canon_xyz_deg: [f32; 3],
        pivot: Vec3,
        tip_local: Vec3,
    ) -> (Vec3, Quat) {
        let prop_rot = (bone_canon_world_rot * canonical_xyz_deg_to_quat(rot_canon_xyz_deg)).normalize();
        let centroid = bone_world_pos + bone_canon_world_rot.mul_vec3(Vec3::from_array(offset_canon));
        (centroid + prop_rot.mul_vec3(tip_local - pivot), prop_rot)
    }

    #[test]
    fn rage_yxz_and_canonical_xyz_euler_round_trips_are_exact() {
        for &deg in &[
            [0.0f32, 0.0, 0.0],
            [12.0, -37.0, 81.0],
            [-60.0, 20.0, -170.0],
            [89.0, 5.0, 45.0],
        ] {
            let q = canonical_xyz_deg_to_quat(deg);
            let yxz = euler_xyz_deg_to_rage_yxz_deg(deg);
            assert!(rage_yxz_deg_to_quat(yxz).angle_between(q).to_degrees() < 1e-3);
            assert!(rage_yxz_deg_to_quat(quat_to_rage_yxz_deg(q)).angle_between(q).to_degrees() < 1e-3);
            assert!(canonical_xyz_deg_to_quat(quat_to_canonical_xyz_deg(q)).angle_between(q).to_degrees() < 1e-3);
        }
    }

    #[test]
    fn canonical_prop_tip_matches_rage_attach_entity_on_a_pose_rdr2_and_t_pose_rigs() {
        // Bottle-like prop with an asymmetric model origin (pivot 14 mm off-centre along +Z).
        let min = [-0.022f32, -0.022, -0.095];
        let max = [0.022f32, 0.022, 0.123];
        let pivot = Vec3::new(
            0.5 * (min[0] + max[0]),
            0.5 * (min[1] + max[1]),
            0.5 * (min[2] + max[2]),
        );
        let tip_local = Vec3::new(0.0, 0.0, max[2]);
        let offset_canon = [-0.035f32, 0.012, -0.02];
        let rot_canon_xyz = [8.0f32, -95.0, 14.0];

        // RDR2 A-pose: `canon_to_rest = I`, `rest_root_to_live_root = R_z(pi)`; right hand virtual
        // T-pose frame with a rolled bone axis. GTA VI-style T-pose: `canon_to_rest = R_z(pi)`,
        // `rest_root_to_live_root = I`, hand frame = bone-axis roll only.
        let rz = Quat::from_rotation_z(PI);
        let rigs = [
            (
                "rdr2_a_pose",
                (rz * Quat::from_euler(EulerRot::XYZ, 0.3, -1.2, 2.1)).normalize(),
                // Live animated hand object rot: retarget frame + elbow/shoulder droop deltas.
                (Quat::from_euler(EulerRot::XYZ, -0.69, 0.25, 0.5)
                    * rz
                    * Quat::from_euler(EulerRot::XYZ, 0.3, -1.2, 2.1))
                .normalize(),
            ),
            (
                "gta6_t_pose",
                Quat::from_rotation_y(core::f32::consts::FRAC_PI_2),
                (Quat::from_euler(EulerRot::XYZ, 0.4, -0.2, -0.9)
                    * Quat::from_rotation_y(core::f32::consts::FRAC_PI_2))
                .normalize(),
            ),
        ];
        for (label, live_retarget_obj, live_hand_obj) in rigs {
            for &(yaw_deg, ent_pos) in &[
                (0.0f32, Vec3::new(0.0, 0.0, 0.0)),
                (35.0, Vec3::new(-812.4, 553.1, 112.7)),
                (-140.0, Vec3::new(2210.0, -1630.5, 41.2)),
            ] {
                let pm_q = Quat::from_rotation_z(yaw_deg.to_radians());
                let canon_root_q = (pm_q * rz).normalize();
                let bone_obj_pos = Vec3::new(0.21, 0.43, 1.12);
                let bone_world_pos = ent_pos + pm_q.mul_vec3(bone_obj_pos);
                let bone_world_rot_rage = (pm_q * live_hand_obj).normalize();
                // Canonical bone world rotation via the live READ path (`sample_live_world_bones_fast`).
                let bone_canon_world = live_object_rot_to_canonical_world_rot(
                    live_hand_obj,
                    live_retarget_obj.to_array(),
                    canon_root_q,
                );

                let (tip_canon, prop_rot_canon) = canonical_prop_tip_world(
                    bone_world_pos,
                    bone_canon_world,
                    offset_canon,
                    rot_canon_xyz,
                    pivot,
                    tip_local,
                );

                let (eng_off, eng_rot) = canonical_prop_attach_to_engine_local(
                    offset_canon,
                    rot_canon_xyz,
                    live_retarget_obj.to_array(),
                    Some(pivot.to_array()),
                );
                let (origin, prop_rot_rage) =
                    engine_prop_attach_to_world(bone_world_pos, bone_world_rot_rage, eng_off, eng_rot);
                let tip_rage = origin + prop_rot_rage.mul_vec3(tip_local);

                let pos_err_mm = (tip_rage - tip_canon).length() * 1000.0;
                let rot_err_deg = prop_rot_rage.angle_between(prop_rot_canon).to_degrees();
                assert!(
                    pos_err_mm < 0.1,
                    "{label} yaw={yaw_deg}: prop tip mismatch {pos_err_mm:.4} mm"
                );
                assert!(
                    rot_err_deg < 0.1,
                    "{label} yaw={yaw_deg}: prop orientation mismatch {rot_err_deg:.4} deg"
                );
                // Centroid also agrees (pivot compensation).
                let centroid_rage = origin + prop_rot_rage.mul_vec3(pivot);
                let centroid_canon = bone_world_pos + bone_canon_world.mul_vec3(Vec3::from_array(offset_canon));
                assert!((centroid_rage - centroid_canon).length() * 1000.0 < 0.1);
            }
        }
    }

    #[test]
    fn hand_to_ph_socket_retarget_preserves_world_prop_pose() {
        let rz = Quat::from_rotation_z(PI);
        let lr_hand = (rz * Quat::from_euler(EulerRot::XYZ, 0.2, -1.0, 1.7)).normalize();
        // PH_R_Hand: rigid child with an arbitrary engine-local offset/rotation.
        let ph_default_pos = [0.095f32, 0.012, -0.018];
        let ph_default_rot = Quat::from_euler(EulerRot::XYZ, 0.15, 0.35, -0.6);
        let lr_ph = (lr_hand * ph_default_rot).normalize();
        let (sock_pos, sock_rot) = canonical_socket_pose_in_parent(
            lr_hand.to_array(),
            lr_ph.to_array(),
            ph_default_pos,
            ph_default_rot.to_array(),
        );
        assert!(sock_rot.angle_between(Quat::IDENTITY) < 1e-4, "PH inherits hand canonical frame");

        let offset_hand = [0.02f32, -0.04, 0.03];
        let rot_hand = [15.0f32, 70.0, -25.0];
        let pivot = [0.0f32, 0.0, 0.014];
        let (off_sock, rot_sock) =
            retarget_prop_offset_between_hand_and_socket(offset_hand, rot_hand, sock_pos.to_array(), sock_rot);

        let pm_q = Quat::from_rotation_z(0.8);
        let hand_world_pos = Vec3::new(10.0, -3.0, 1.2);
        let live_hand_obj = (Quat::from_euler(EulerRot::XYZ, -0.4, 0.3, 0.2) * lr_hand).normalize();
        let hand_world_rot = (pm_q * live_hand_obj).normalize();
        let ph_world_rot = (hand_world_rot * ph_default_rot).normalize();
        let ph_world_pos = hand_world_pos + hand_world_rot.mul_vec3(Vec3::from_array(ph_default_pos));

        let (o_h, r_h) = canonical_prop_attach_to_engine_local(offset_hand, rot_hand, lr_hand.to_array(), Some(pivot));
        let (wp_h, wq_h) = engine_prop_attach_to_world(hand_world_pos, hand_world_rot, o_h, r_h);
        let (o_s, r_s) = canonical_prop_attach_to_engine_local(off_sock, rot_sock, lr_ph.to_array(), Some(pivot));
        let (wp_s, wq_s) = engine_prop_attach_to_world(ph_world_pos, ph_world_rot, o_s, r_s);
        assert!((wp_h - wp_s).length() * 1000.0 < 0.1, "socket routing moved prop");
        assert!(wq_h.angle_between(wq_s).to_degrees() < 0.1, "socket routing rotated prop");
    }
}
