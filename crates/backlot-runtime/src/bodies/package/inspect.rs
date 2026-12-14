//! Startup-only isolated limb inspection. Both pieces use one rest-space transform.
//! Never fall back to displaying the source mesh when a crop is unsupported.
use super::{LoadedPart, Texture};
use backlot_bridge::bones::*;
use backlot_native::dx12_overlay::{InspectMesh, InspectPart, InspectVertex};
use backlot_stage::body_mesh::BodyMeshVertex;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
pub(super) enum Limb {
    Arm,
    Leg,
}

impl Limb {
    // Conservative metre bounds for the imported A-pose. The left side is +X.
    // A canonical weight majority is mandatory even inside the spatial window.
    fn eligible(self, part: &LoadedPart, v: &BodyMeshVertex, distal: bool) -> bool {
        let [x, y, z] = v.pos;
        let inside = match self {
            Self::Arm => {
                (0.235..=0.55).contains(&x)
                    && (-0.24..=0.15).contains(&y)
                    && (0.70..=1.205).contains(&z)
            }
            Self::Leg => {
                (0.055..=0.34).contains(&x)
                    && (-0.24..=0.21).contains(&y)
                    && (-0.055..=0.38).contains(&z)
            }
        };
        if !inside {
            return false;
        }
        let mut weight = 0.;
        for (index, w) in v.bone_ids.into_iter().zip(v.bone_weights) {
            if w == 0. {
                continue;
            }
            let bone = part.mesh.bones[index as usize].canonical_bone_id;
            let allowed = match self {
                Self::Leg => bone == SKEL_L_CALF || (distal && bone == SKEL_L_FOOT),
                Self::Arm => {
                    bone == SKEL_L_FOREARM
                        || (distal
                            && matches!(
                                bone,
                                SKEL_L_HAND
                                    | SKEL_L_FINGER00
                                    | SKEL_L_FINGER01
                                    | SKEL_L_FINGER02
                                    | SKEL_L_FINGER10
                                    | SKEL_L_FINGER11
                                    | SKEL_L_FINGER12
                                    | SKEL_L_FINGER13
                                    | SKEL_L_FINGER20
                                    | SKEL_L_FINGER21
                                    | SKEL_L_FINGER22
                                    | SKEL_L_FINGER23
                                    | SKEL_L_FINGER30
                                    | SKEL_L_FINGER31
                                    | SKEL_L_FINGER32
                                    | SKEL_L_FINGER33
                                    | SKEL_L_FINGER40
                                    | SKEL_L_FINGER41
                                    | SKEL_L_FINGER42
                                    | SKEL_L_FINGER43
                            ))
                }
            };
            if allowed {
                weight += w;
            }
        }
        weight > 0.5
    }

    fn cut(self) -> f32 {
        match self {
            Self::Arm => 1.16,
            Self::Leg => 0.305,
        }
    }

    // Look towards the back of the hand or the outer edge of the foot.
    fn rotate(self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        let (yaw, pitch): (f32, f32) = match self {
            Self::Arm => (-74., 8.),
            Self::Leg => (-56., 15.),
        };
        let (s, c) = yaw.to_radians().sin_cos();
        let (u, v) = pitch.to_radians().sin_cos();
        let depth = s * x + c * y;
        [c * x - s * y, v * depth - u * z, u * depth + v * z]
    }
}

fn mip(tex: &Texture) -> Option<&[u8]> {
    let block = match tex.dxgi {
        71 | 72 => 8,
        74 | 75 | 77 | 78 | 98 | 99 => 16,
        _ => return None,
    };
    if tex.levels == 0
        || [tex.width, tex.height]
            .into_iter()
            .any(|n| !(4..=2048).contains(&n) || !n.is_multiple_of(4))
    {
        return None;
    }
    tex.bytes
        .get(..((tex.width / 4) * (tex.height / 4) * block) as usize)
}

fn vertex(v: &BodyMeshVertex) -> InspectVertex {
    InspectVertex {
        pos: v.pos,
        normal: v.normal,
        uv: v.uv,
    }
}

// Clip the proximal rim at one plane, preserving interpolated UVs and normals.
// Leave the imported seam and open cut edge untouched (no generated cap).
fn intersect(a: &BodyMeshVertex, b: &BodyMeshVertex, z: f32) -> InspectVertex {
    let t = (z - a.pos[2]) / (b.pos[2] - a.pos[2]);
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    InspectVertex {
        pos: std::array::from_fn(|i| lerp(a.pos[i], b.pos[i])),
        normal: std::array::from_fn(|i| lerp(a.normal[i], b.normal[i])),
        uv: std::array::from_fn(|i| lerp(a.uv[i], b.uv[i])),
    }
}

fn crop(part: &LoadedPart, limb: Limb, distal: bool) -> Option<InspectPart> {
    let tex = part.maps[0].as_ref()?;
    let diffuse = mip(tex)?;
    let mesh = &part.mesh;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let mut remap = vec![u32::MAX; mesh.vertices.len()];
    let cut = limb.cut();
    for tri in mesh.indices.as_chunks::<3>().0 {
        let tri = tri.map(|i| i as usize);
        if !tri
            .iter()
            .all(|&i| limb.eligible(part, &mesh.vertices[i], distal))
        {
            continue;
        }
        let mut polygon = [0; 4];
        let mut n = 0;
        let mut prev = &mesh.vertices[tri[2]];
        for i in tri {
            let v = &mesh.vertices[i];
            if (prev.pos[2] <= cut) != (v.pos[2] <= cut) {
                polygon[n] = vertices.len() as u32;
                vertices.push(intersect(prev, v, cut));
                n += 1;
            }
            if v.pos[2] <= cut {
                if remap[i] == u32::MAX {
                    remap[i] = vertices.len() as u32;
                    vertices.push(vertex(v));
                }
                polygon[n] = remap[i];
                n += 1;
            }
            prev = v;
        }
        for i in 2..n {
            indices.extend([polygon[0], polygon[i - 1], polygon[i]]);
        }
        if vertices.len() > 65_536 || indices.len() > 393_216 {
            return None;
        }
    }
    if indices.is_empty() {
        return None;
    }
    Some(InspectPart {
        vertices,
        indices,
        diffuse: diffuse.to_vec(),
        width: tex.width,
        height: tex.height,
        dxgi: tex.dxgi,
    })
}

pub(super) fn build(body: &LoadedPart, end: &LoadedPart, limb: Limb) -> Option<Arc<InspectMesh>> {
    let mut parts = vec![crop(body, limb, false)?, crop(end, limb, true)?];
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for v in parts.iter_mut().flat_map(|p| &mut p.vertices) {
        v.pos = limb.rotate(v.pos);
        let length = v.normal[0].hypot(v.normal[1]).hypot(v.normal[2]);
        if !length.is_finite() || length <= f32::EPSILON {
            return None;
        }
        v.normal = limb.rotate(v.normal.map(|n| n / length));
        for i in 0..3 {
            lo[i] = lo[i].min(v.pos[i]);
            hi[i] = hi[i].max(v.pos[i]);
        }
    }
    // Bound every yaw, not just the first frame.
    let mut radius = 0f32;
    for v in parts.iter_mut().flat_map(|p| &mut p.vertices) {
        v.pos = std::array::from_fn(|i| v.pos[i] - (hi[i] + lo[i]) * 0.5);
        radius = radius.max(v.pos[0].hypot(v.pos[1])).max(v.pos[2].abs());
    }
    if radius < 0.01 {
        return None;
    }
    for v in parts.iter_mut().flat_map(|p| &mut p.vertices) {
        v.pos = v.pos.map(|c| c * (0.88 / radius));
    }
    let id = NEXT_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |prev| {
            prev.checked_add(1)
        })
        .ok()?;
    Some(Arc::new(InspectMesh { id, parts }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(bone: u16, z: f32) -> LoadedPart {
        let mut mesh = crate::bodies::catalog::tests::fixture();
        mesh.bones[0].canonical_bone_id = bone;
        mesh.vertices.truncate(3);
        for (v, pos) in
            mesh.vertices
                .iter_mut()
                .zip([[0.35, 0., 1.06], [0.39, 0., 1.06], [0.36, 0.02, z]])
        {
            v.pos = pos;
            v.normal = [0., -1., 0.];
        }
        mesh.vertices[2].uv = [1., 1.];
        let diffuse = Texture {
            width: 4,
            height: 4,
            levels: 2,
            dxgi: 71,
            bytes: (0..16).collect(),
        };
        LoadedPart {
            mesh,
            normal_space: "model".into(),
            maps: [Some(diffuse), None, None, None],
        }
    }

    #[test]
    fn shared_transform_preserves_seam_and_rejects_unrelated_geometry() {
        let mut body = part(SKEL_L_FOREARM, 1.19);
        let mut hand = part(SKEL_L_HAND, 0.9);
        let view = build(&body, &hand, Limb::Arm).unwrap();
        let arm = &view.parts[0];
        let fingers = &view.parts[1];
        assert_eq!(arm.indices.len(), 6);
        assert_eq!(arm.diffuse, [0, 1, 2, 3, 4, 5, 6, 7]);
        assert!(arm.vertices.iter().any(|v| v.uv[0] > 0. && v.uv[0] < 1.));
        for seam in &fingers.vertices[..2] {
            assert!(arm
                .vertices
                .iter()
                .any(|v| v.pos == seam.pos && v.normal == seam.normal));
        }
        body.mesh.bones[0].canonical_bone_id = SKEL_SPINE3;
        assert!(build(&body, &hand, Limb::Arm).is_none());
        body.mesh.bones[0].canonical_bone_id = SKEL_L_FOREARM;
        hand.mesh.vertices[0].pos[0] *= -1.;
        assert!(build(&body, &hand, Limb::Arm).is_none());
        hand.mesh.vertices[0].pos[0] *= -1.;
        hand.maps[0] = None;
        assert!(build(&body, &hand, Limb::Arm).is_none());
    }
}
