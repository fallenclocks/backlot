//! A single solved rehearsal take. Bone transforms in the audit are already in world space.
mod mesh;

use backlot_bridge::bones::{bone_id_to_name, BIPED_V1_PARENTS};
use backlot_stage::{ActorRigPose, AuditKeyFrame, AuditSceneResult};
use glam::{Mat4, Quat, Vec3};
use serde_json::{json, Value};

const COUNT: usize = BIPED_V1_PARENTS.len();
type Pose = [Joint; COUNT];

#[derive(Clone, Copy)]
struct Joint {
    p: Vec3,
    q: Quat,
}

impl Joint {
    fn convert(position: [f32; 3], rotation: [f32; 4]) -> Result<Self, String> {
        let [x, y, z] = position;
        let p = Vec3::new(x, z, -y);
        let q = Quat::from_array(rotation);
        if !p.is_finite() || !q.length_squared().is_finite() || q.length_squared() < 1e-12 {
            return Err("Invalid position or quaternion in solved pose".into());
        }
        let basis = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
        Ok(Self {
            p,
            q: (basis * q.normalize() * basis.conjugate()).normalize(),
        })
    }

    fn relative(self, parent: Self) -> Self {
        let inv = parent.q.conjugate();
        Self {
            p: inv * (self.p - parent.p),
            q: (inv * self.q).normalize(),
        }
    }
}

fn world(pose: &ActorRigPose) -> Result<Pose, String> {
    // The separate actor root is metadata. SKEL_ROOT already contains its transform.
    Joint::convert(pose.root.position, pose.root.rotation)?;
    if pose.bones.len() != COUNT {
        return Err(format!(
            "{} needs exactly {COUNT} joint transforms",
            pose.role
        ));
    }
    let mut joints = [Joint {
        p: Vec3::ZERO,
        q: Quat::IDENTITY,
    }; COUNT];
    for (index, (id, _)) in BIPED_V1_PARENTS.iter().enumerate() {
        let (_, tf) = pose
            .bones
            .iter()
            .find(|(bone, _)| bone == id)
            .ok_or_else(|| format!("{} has missing or duplicate joints near {id}", pose.role))?;
        joints[index] = Joint::convert(tf.position, tf.rotation)?;
    }
    Ok(joints)
}

#[derive(Default)]
struct Buffer {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Buffer {
    // Each stream consists of whole 32-bit words, including the packed four joint indices.
    fn stream(
        &mut self,
        kind: &str,
        component: u32,
        count: usize,
        bytes: impl Iterator<Item = u8>,
    ) -> usize {
        let offset = self.bytes.len();
        self.bytes.extend(bytes);
        let index = self.views.len();
        self.views
            .push(json!({"buffer":0,"byteOffset":offset,"byteLength":self.bytes.len()-offset}));
        self.accessors
            .push(json!({"bufferView":index,"componentType":component,"count":count,"type":kind}));
        index
    }

    fn floats<const N: usize>(&mut self, kind: &str, data: &[[f32; N]]) -> Result<usize, String> {
        let mut min = [f32::INFINITY; N];
        let mut max = [f32::NEG_INFINITY; N];
        for row in data {
            for (i, &value) in row.iter().enumerate() {
                if !value.is_finite() {
                    return Err("Nonfinite animation or mesh data".into());
                }
                min[i] = min[i].min(value);
                max[i] = max[i].max(value);
            }
        }
        let id = self.stream(
            kind,
            5126,
            data.len(),
            data.iter().flatten().flat_map(|v| v.to_le_bytes()),
        );
        if N == 1 || N == 3 {
            self.accessors[id]["min"] = json!(min.as_slice());
            self.accessors[id]["max"] = json!(max.as_slice());
        }
        Ok(id)
    }

    fn finish(self, mut doc: Value) -> Result<Vec<u8>, String> {
        doc["buffers"] = json!([{"byteLength":self.bytes.len()}]);
        doc["bufferViews"] = Value::Array(self.views);
        doc["accessors"] = Value::Array(self.accessors);
        let mut header = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
        header.resize(header.len().next_multiple_of(4), b' ');
        let length =
            u32::try_from(28 + header.len() + self.bytes.len()).map_err(|_| "GLB exceeds 4 GiB")?;
        let mut out = Vec::with_capacity(length as usize);
        out.extend(b"glTF");
        out.extend(2u32.to_le_bytes());
        out.extend(length.to_le_bytes());
        for (kind, data) in [(b"JSON", header), (b"BIN\0", self.bytes)] {
            out.extend((data.len() as u32).to_le_bytes());
            out.extend(kind);
            out.extend(data);
        }
        Ok(out)
    }
}

fn timeline(frames: &[AuditKeyFrame]) -> Result<Vec<[f32; 1]>, String> {
    let first = frames.first().ok_or("No solved frames")?;
    let [a, b] = first.poses.as_slice() else {
        return Err("Expected two actors".into());
    };
    if a.role.trim().is_empty()
        || b.role.trim().is_empty()
        || a.role == b.role
        || a.actor == b.actor
    {
        return Err("Expected two distinct roles and actors".into());
    }
    let mut times = Vec::with_capacity(frames.len());
    let mut last_clip = 0.;
    let mut last_time = -1.;
    for (i, frame) in frames.iter().enumerate() {
        let clip = frame.clip_time_sec.ok_or("Missing clip time")?;
        let time = frame.time_sec - first.time_sec;
        if first.tick.checked_add(i as u64) != Some(frame.tick)
            || frame.node_id != first.node_id
            || !clip.is_finite()
            || clip <= last_clip
            || !time.is_finite()
            || time <= last_time
            || frame.time_sec < 0.
        {
            return Err(format!(
                "Expected consecutive ticks and increasing sample times at tick {}",
                frame.tick
            ));
        }
        if frame.poses.len() != 2
            || frame
                .poses
                .iter()
                .zip(&first.poses)
                .any(|(p, original)| p.role != original.role || p.actor != original.actor)
        {
            return Err(format!("Actor or role changed at tick {}", frame.tick));
        }
        last_clip = clip;
        last_time = time;
        times.push([time]);
    }
    Ok(times)
}

pub(super) fn encode(
    scene: &AuditSceneResult,
    pair_number: usize,
    fps: u32,
    stage1: bool,
    frames: &[AuditKeyFrame],
) -> Result<Vec<u8>, String> {
    let pair = pair_number
        .checked_sub(1)
        .and_then(|i| scene.pairs.get(i))
        .ok_or("Invalid one-based pair number")?;
    if fps == 0 {
        return Err("Expected positive fps".into());
    }
    let times = timeline(frames)?;
    let mut buffer = Buffer::default();
    let input = buffer.floats("SCALAR", &times)?;
    let mut nodes = Vec::new();
    let mut skins = Vec::new();
    let mut meshes = Vec::new();
    let mut roots = Vec::new();
    let mut channels = Vec::new();
    let mut samplers = Vec::new();
    let roles: Vec<_> = frames[0].poses.iter().map(|p| &p.role).collect();
    for (actor, role) in roles.iter().enumerate() {
        let poses = frames
            .iter()
            .map(|f| world(&f.poses[actor]))
            .collect::<Result<Vec<_>, _>>()?;
        let bind = &poses[0];
        // Blender groups skeleton roots sharing a parent into one armature.
        // A distinct identity parent keeps each actor's canonical joint names intact.
        let name = format!("Backlot_{:02}_{role}", actor + 1);
        roots.push(nodes.len());
        let base = nodes.len() + 1;
        nodes.push(json!({"name":format!("{name}_armature"),"children":[base]}));
        for (j, &(id, parent)) in BIPED_V1_PARENTS.iter().enumerate() {
            let parent =
                parent.and_then(|p| BIPED_V1_PARENTS.iter().position(|&(bone, _)| bone == p));
            let mut translations = Vec::with_capacity(poses.len());
            let mut rotations = Vec::with_capacity(poses.len());
            let mut previous = Quat::IDENTITY;
            for pose in &poses {
                let local = parent.map_or(pose[j], |p| pose[j].relative(pose[p]));
                let q = if local.q.dot(previous) < 0. {
                    -local.q
                } else {
                    local.q
                };
                translations.push(local.p.to_array());
                rotations.push(q.to_array());
                previous = q;
            }
            let mut node = json!({"name":bone_id_to_name(id).ok_or("Unknown biped joint")?,
                "translation":translations[0], "rotation":rotations[0]});
            let children: Vec<_> = BIPED_V1_PARENTS
                .iter()
                .enumerate()
                .filter_map(|(i, &(_, p))| (p == Some(id)).then_some(base + i))
                .collect();
            if !children.is_empty() {
                node["children"] = json!(children);
            }
            nodes.push(node);
            for (path, output) in [
                ("translation", buffer.floats("VEC3", &translations)?),
                ("rotation", buffer.floats("VEC4", &rotations)?),
            ] {
                channels
                    .push(json!({"sampler":samplers.len(),"target":{"node":base+j,"path":path}}));
                samplers.push(json!({"input":input,"output":output,"interpolation":"LINEAR"}));
            }
        }
        let inverse = bind.map(|joint| {
            let inv = joint.q.conjugate();
            Mat4::from_rotation_translation(inv, inv * -joint.p).to_cols_array()
        });
        let matrices = buffer.floats("MAT4", &inverse)?;
        skins.push(json!({"name":format!("{name}_rig"),"skeleton":base,
            "joints":(base..base+COUNT).collect::<Vec<_>>(),"inverseBindMatrices":matrices}));
        meshes.push(json!({"name":name,"primitives":[mesh::primitive(&mut buffer,bind,actor)?]}));
        roots.push(nodes.len());
        nodes.push(json!({"name":name,"mesh":actor,"skin":actor,"extras":{"backlot_role":role,"backlot_slot":actor+1}}));
    }
    let metadata = json!({"version":1,"pack_id":scene.pack_id,"scene_id":scene.scene_id,
        "pair_number":pair_number,"roles":roles,"builds":[pair.initiator_build,pair.target_build],
        "fps":fps,"stage1_ik":stage1,"passed":pair.passed,
        "ticks":frames.iter().map(|f| f.tick).collect::<Vec<_>>(),
        "clip_times_sec":frames.iter().map(|f| f.clip_time_sec).collect::<Vec<_>>(),
        "scene_times_sec":frames.iter().map(|f| f.time_sec).collect::<Vec<_>>()});
    buffer.finish(json!({
        "asset":{"version":"2.0","generator":"Backlot offline audit"},
        "scene":0,"scenes":[{"name":scene.scene_id,"nodes":roots}],
        "nodes":nodes,"skins":skins,"meshes":meshes,
        "materials":[{"name":"Satin enamel","pbrMetallicRoughness":{"metallicFactor":0.08,"roughnessFactor":0.46}}],
        "animations":[{"name":scene.scene_id,"channels":channels,"samplers":samplers}],
        "extras":{"backlot":metadata}
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basis_and_parent_local_round_trip() {
        let parent = Joint::convert([1., 2., 3.], Quat::from_rotation_z(0.9).to_array()).unwrap();
        let child = Joint::convert([0., 4., 2.], Quat::from_rotation_y(0.3).to_array()).unwrap();
        assert_eq!(parent.p, Vec3::new(1., 3., -2.));
        assert!((parent.q * Vec3::X).abs_diff_eq(Quat::from_rotation_y(0.9) * Vec3::X, 1e-6));
        let local = child.relative(parent);
        assert!((parent.p + parent.q * local.p).abs_diff_eq(child.p, 1e-6));
        assert!((parent.q * local.q).abs_diff_eq(child.q, 1e-6));
    }

    #[test]
    fn invalid_transforms_are_rejected() {
        assert!(Joint::convert([f32::NAN; 3], Quat::IDENTITY.to_array()).is_err());
        assert!(Joint::convert([0.; 3], [0.; 4]).is_err());
        assert!(Joint::convert([0.; 3], [f32::INFINITY; 4]).is_err());
    }
}
