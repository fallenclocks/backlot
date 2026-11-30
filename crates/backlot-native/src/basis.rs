use core::f32::consts::PI;

use backlot_bridge::TransformPod;
use glam::{EulerRot, Quat};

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
