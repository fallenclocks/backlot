//! Rigidly weighted shells around the first solved pose. Colors are linear RGB.
use super::{Buffer, Pose};
use glam::{Quat, Vec3};
use serde_json::{json, Value};
use std::f32::consts::{PI, TAU};

type Color = [f32; 3];
const DARK: Color = [0.023, 0.041, 0.067];
const TRIM: Color = [0.75, 0.88, 0.89];

#[derive(Default)]
struct Geometry {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<Color>,
    joints: Vec<[u8; 4]>,
    indices: Vec<u32>,
}

impl Geometry {
    // Revolve a tapered oval from bottom to top. Share both poles and wrap the seam.
    fn shell(
        &mut self,
        joint: usize,
        center: Vec3,
        orientation: Quat,
        radii: Vec3,
        taper: f32,
        color: Color,
    ) {
        const RINGS: u32 = 12;
        const SIDES: u32 = 20;
        let base = self.positions.len() as u32;
        let vertex = |row: u32, side: u32| match row {
            0 => base,
            RINGS => base + 1 + (RINGS - 1) * SIDES,
            _ => base + 1 + (row - 1) * SIDES + side % SIDES,
        };
        for row in 0..=RINGS {
            let (y, radius) = (PI * (row as f32 / RINGS as f32 - 0.5)).sin_cos();
            let width = 1. + y * taper;
            for side in 0..if row == 0 || row == RINGS { 1 } else { SIDES } {
                let (x, z) = (TAU * side as f32 / SIDES as f32).sin_cos();
                let radial = Vec3::new(x, 0., z);
                let point = radial * (radius * width) + Vec3::Y * y;
                let normal = radial * radius + Vec3::Y * (y * width - taper * radius * radius);
                self.positions
                    .push((center + orientation * (point * radii)).to_array());
                self.normals
                    .push((orientation * (normal / radii).normalize()).to_array());
                self.colors.push(color);
                self.joints.push([joint as u8, 0, 0, 0]);
            }
        }
        for row in 0..RINGS {
            for side in 0..SIDES {
                let a = vertex(row, side);
                let b = vertex(row, side + 1);
                let c = vertex(row + 1, side);
                let d = vertex(row + 1, side + 1);
                if row > 0 {
                    self.indices.extend([a, b, c]);
                }
                if row + 1 < RINGS {
                    self.indices.extend([b, d, c]);
                }
            }
        }
    }
}

pub(super) fn primitive(buffer: &mut Buffer, pose: &Pose, actor: usize) -> Result<Value, String> {
    let paint = [[0.025, 0.51, 0.48], [0.98, 0.29, 0.065]][actor];
    let mut geo = Geometry::default();
    // Indices follow BIPED_V1_PARENTS. Shoulder span sets the width of the fitted shells.
    let span = pose[9].p.distance(pose[13].p);
    let scale = (span / 0.39).clamp(0.7, 1.4);
    let mut part = |joint: usize, offset: [f32; 3], size: [f32; 3], taper, color| {
        let bind = pose[joint];
        geo.shell(
            joint,
            bind.p + bind.q * (Vec3::from_array(offset) * scale),
            bind.q,
            Vec3::from_array(size) * scale,
            taper,
            color,
        );
    };
    part(1, [0., 0.008, 0.], [0.169, 0.111, 0.106], 0.08, paint);
    part(2, [0., 0., 0.], [0.122, 0.099, 0.086], 0., DARK);
    part(3, [0., 0., 0.], [0.133, 0.15, 0.093], 0.14, paint);
    part(4, [0., 0.017, 0.], [0.181, 0.173, 0.113], 0.18, paint);
    part(5, [0., -0.033, 0.], [0.196, 0.097, 0.099], -0.16, paint);
    part(6, [0., 0., 0.], [0.052, 0.084, 0.052], 0., DARK);
    part(7, [0., 0.012, 0.], [0.093, 0.125, 0.105], 0.15, paint);
    part(7, [0., 0.018, 0.075], [0.082, 0.042, 0.041], 0., DARK);
    part(7, [0., 0.023, 0.112], [0.041, 0.006, 0.006], 0., TRIM);
    // Endpoint dimensions are metric. Shoulder span must not change reach or sole height.
    let mut endpoint = |joint: usize, offset: [f32; 3], size: [f32; 3], color| {
        let bind = pose[joint];
        geo.shell(
            joint,
            bind.p + bind.q * Vec3::from_array(offset),
            bind.q,
            Vec3::from_array(size),
            0.,
            color,
        );
    };
    for (hand, sign, foot) in [(11, 1., 18), (15, -1., 21)] {
        // Mirrored cuffs, palms, knuckle band and rounded finger caps. The distal
        // tip is 118 mm along local X. Keep the thumb close to the wrist.
        endpoint(hand, [0.017 * sign, 0., 0.], [0.012, 0.033, 0.03], DARK);
        endpoint(hand, [0.047 * sign, 0., 0.], [0.038, 0.034, 0.028], paint);
        endpoint(hand, [0.074 * sign, 0., 0.], [0.013, 0.031, 0.025], DARK);
        endpoint(hand, [0.089 * sign, 0., 0.], [0.029, 0.032, 0.026], paint);
        endpoint(hand, [0.045 * sign, 0., 0.024], [0.022, 0.012, 0.01], TRIM);

        // The neutral ankle sits 20 mm above the floor. Scale only the footprint.
        endpoint(
            foot,
            [0., 0.023, 0.],
            [0.042 * scale, 0.035, 0.045 * scale],
            DARK,
        );
        endpoint(
            foot,
            [0., 0.032, 0.067 * scale],
            [0.06 * scale, 0.042, 0.135 * scale],
            paint,
        );
        endpoint(
            foot,
            [0., -0.005, 0.067 * scale],
            [0.062 * scale, 0.015, 0.137 * scale],
            DARK,
        );
    }
    for (joint, width) in [
        (9, 0.058),
        (10, 0.047),
        (13, 0.058),
        (14, 0.047),
        (16, 0.084),
        (17, 0.062),
        (19, 0.084),
        (20, 0.062),
    ] {
        let start = pose[joint].p;
        let end = pose[joint + 1].p;
        let axis = end - start;
        let direction = axis
            .try_normalize()
            .ok_or("Degenerate limb in solved bind pose")?;
        let q = Quat::from_rotation_arc(Vec3::Y, direction);
        let r = width * scale;
        let socket = if matches!(joint, 16 | 19) { 0.73 } else { 0.86 };
        geo.shell(joint, start, q, Vec3::splat(socket * r), 0., DARK);
        geo.shell(
            joint,
            start.lerp(end, 0.49),
            q,
            Vec3::new(r, axis.length() * 0.53, r),
            -0.2,
            paint,
        );
        // Ankles have raised sockets above. A ball centered on the joint would sink through the floor.
        if !matches!(joint, 17 | 20) {
            geo.shell(joint + 1, end, q, Vec3::splat(0.62 * r), 0., DARK);
        }
    }
    let n = geo.positions.len();
    let positions = buffer.floats("VEC3", &geo.positions)?;
    let normals = buffer.floats("VEC3", &geo.normals)?;
    let colors = buffer.floats("VEC3", &geo.colors)?;
    let joints = buffer.stream("VEC4", 5121, n, geo.joints.into_iter().flatten());
    let weights = buffer.floats("VEC4", &vec![[1., 0., 0., 0.]; n])?;
    let indices = buffer.stream(
        "SCALAR",
        5125,
        geo.indices.len(),
        geo.indices.into_iter().flat_map(u32::to_le_bytes),
    );
    for attribute in [positions, normals, colors, joints, weights] {
        buffer.views[attribute]["target"] = json!(34962); // ARRAY_BUFFER
    }
    buffer.views[indices]["target"] = json!(34963); // ELEMENT_ARRAY_BUFFER
    Ok(
        json!({"attributes":{"POSITION":positions,"NORMAL":normals,"COLOR_0":colors,
        "JOINTS_0":joints,"WEIGHTS_0":weights},"indices":indices,"material":0}),
    )
}
