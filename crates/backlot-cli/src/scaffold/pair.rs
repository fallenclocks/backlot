use backlot_bridge::bones::{
    BIPED_V1_PARENTS, SKEL_L_UPPER_ARM, SKEL_PELVIS, SKEL_ROOT, SKEL_R_UPPER_ARM,
};
use backlot_stage::bclip::{fnv1a_64, Bclip, BclipFlags, BclipHeader, BclipTrack, BCLIP_VERSION};
use glam::Quat;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) const AUDIT: &str = "backlot-cli audit . --expect expectations.toml --review review.html --matrix full --fps 60 --format json";
pub(super) const REACH_AUDIT: &str = "backlot-cli audit . --expect expectations.toml --review after.html --matrix full --fps 60 --stage1-ik --format json";
const FPS: u16 = 30;
const KEYS: u32 = 121;
const ROLES: [&str; 2] = ["initiator", "target"];

fn clip(name: &str, target: bool) -> Bclip {
    let mut tracks = Vec::new();
    for (bone_id, _) in BIPED_V1_PARENTS {
        if bone_id == SKEL_ROOT {
            continue;
        }
        let rest = match bone_id {
            SKEL_PELVIS if target => Quat::from_rotation_z(std::f32::consts::PI),
            SKEL_L_UPPER_ARM => Quat::from_rotation_y(70f32.to_radians()),
            SKEL_R_UPPER_ARM => Quat::from_rotation_y(-70f32.to_radians()),
            _ => Quat::IDENTITY,
        };
        let rotations = vec![rest.to_array(); KEYS as usize];
        let translations = (bone_id == SKEL_PELVIS)
            .then(|| vec![[0., if target { -0.625 } else { 0.375 }, 0.]; KEYS as usize]);
        tracks.push(BclipTrack {
            bone_id,
            translations,
            rotations: Some(rotations),
        });
    }
    Bclip {
        header: BclipHeader {
            version: BCLIP_VERSION,
            flags: BclipFlags::TPOSE_REFERENCE,
            fps: FPS,
            bone_count: tracks.len() as u16,
            frame_count: KEYS,
            marker_count: 0,
            reserved: 950,
            duration_ms: 4000,
            clip_id_hash: fnv1a_64(name.as_bytes()),
        },
        tracks,
        root_motion: None,
        markers: Vec::new(),
    }
}

fn expectations(id: &str) -> String {
    let mut out = format!(
        r#"schema_version = 1
pack_id = "{id}"
scene_id = "turn_and_nod"
"#
    );
    for (role, t, x, z) in [
        ("initiator", 1, 0, 35),
        ("target", 1, 0, 0),
        ("initiator", 3, 0, 0),
        ("target", 3, 22, 0),
        ("initiator", 4, 0, 8),
        ("target", 4, -6, 0),
    ] {
        out.push_str(&format!(
            r#"
[[rotation]]
id = "{role}_head_{t}s"
role = "{role}"
bone = "SKEL_Head"
at_sec = {t}.0
degrees_xyz = [{x}.0, 0.0, {z}.0]
tolerance_deg = 1.0
"#
        ));
    }
    for role in ROLES {
        for side in ["L", "R"] {
            out.push_str(&format!(
                r#"
[[plant]]
id = "{role}_{side}_foot"
role = "{role}"
bone = "SKEL_{side}_Foot"
from_sec = 0.0
to_sec = 4.0
max_drift_mm = 5.0
"#
            ));
        }
    }
    out
}

pub(super) fn generate(dir: &Path, id: &str, reach: bool) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    let mut write = |path: &str, data: &[u8]| {
        let path = dir.join(path);
        fs::write(&path, data).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        files.push(path);
        Ok::<_, String>(())
    };
    fs::create_dir_all(dir.join("clips")).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("keys")).map_err(|e| e.to_string())?;
    let template = include_str!("pair.toml");
    let (scene, manifest, checks, sources) = if reach {
        let scene = "paired_reach";
        let mut manifest = template
            .replace("Turn and nod", "Paired reach")
            .replace("turn_and_nod", scene);
        manifest.push('\n');
        manifest.push_str(include_str!(
            "../../../../tools/dev/paired-reach/paired-hands.toml"
        ));
        let checks = include_str!("../../../../tools/dev/paired-reach/expectations.toml")
            .replace("turn_and_nod", scene)
            .replace("mod.hello", id);
        (
            scene,
            manifest,
            checks,
            [
                include_str!("../../../../tools/dev/paired-reach/keys/initiator.toml"),
                include_str!("../../../../tools/dev/paired-reach/keys/target.toml"),
            ],
        )
    } else {
        (
            "turn_and_nod",
            template.to_owned(),
            expectations(id),
            [include_str!("initiator.toml"), include_str!("target.toml")],
        )
    };
    write("manifest.toml", manifest.replace("$id", id).as_bytes())?;
    write("expectations.toml", checks.as_bytes())?;
    for (role, source) in ROLES.into_iter().zip(sources) {
        let name = format!("{scene}_{role}");
        write(&format!("keys/{role}.toml"), source.as_bytes())?;
        let mut take = clip(&name, role == "target");
        crate::key_clip_cli::bake(&mut take, source)?;
        let bytes = take.try_to_bytes().map_err(|e| e.to_string())?;
        write(&format!("clips/{name}.bclip"), &bytes)?;
    }
    let readme = if reach {
        include_str!("reach.md")
            .replace("$audit", REACH_AUDIT)
            .replace("$id", id)
    } else {
        format!(
            r#"# Turn and nod ({id})

Run these commands from this folder with backlot-cli on your PATH. No game or Blender installation is needed.

```sh
backlot-cli lint manifest.toml
{AUDIT}
```

Open review.html locally. At 1 second the initiator turns 35 degrees around local Z.
At 3 seconds the target nods 22 degrees around local X. The other head stays neutral
at each peak. At 4 seconds the heads finish at +8 Z and -6 X respectively.
All four feet should drift at most 5 mm.

## Edit the turn

In keys/initiator.toml change 35.0 to 20.0 at frame 30. Leave expectations.toml
alone. Run these commands here to bake the smaller turn and check it.

```sh
backlot-cli key-clip clips/turn_and_nod_initiator.bclip --keys keys/initiator.toml --out clips/turn_and_nod_initiator.bclip --format json
{AUDIT}
```

The previous clip is saved as clips/turn_and_nod_initiator.bclip.bak. The
initiator_head_1s check should fail by 15 degrees. Restore 35.0 in the keys
and repeat both commands to recover. Each bake replaces the previous backup.

Each rotation uses local intrinsic XYZ degrees. Move an interior frame to
retime a pose. Keep frames strictly increasing from 0 through 120 (30 fps).
Equal adjacent poses hold still. Use interpolation = "linear" for constant
angular speed between keys or "smooth" for eased starts and stops.
"#
        )
    };
    write("README.md", readme.as_bytes())?;
    Ok(files)
}
