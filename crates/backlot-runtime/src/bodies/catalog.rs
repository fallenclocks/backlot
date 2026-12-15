//! Startup-only catalog. Retain fit factors, labels and shared limb inspection buffers.
use super::package;
use backlot_bridge::bones::{
    SKEL_L_THIGH, SKEL_L_UPPER_ARM, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE3,
};
use backlot_stage::{BodyMeshAsset, MAX_BMESH_BYTES};
use std::{fs, path::Path};

#[derive(Debug, Clone)]
pub(super) struct Preset {
    pub(super) package: Option<package::Package>,
    pub(super) error: Option<String>,
    pub(super) name: String,
    pub(super) scales: [f32; 3],
}

pub(super) fn metadata(path: &Path) -> Option<fs::Metadata> {
    let meta = fs::symlink_metadata(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return None; // FILE_ATTRIBUTE_REPARSE_POINT includes junctions.
        }
    }
    (!meta.is_symlink()).then_some(meta)
}

fn simple_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.trim() == name
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" _-".contains(&b))
}

pub(super) fn load(user_dir: &Path) -> Vec<Preset> {
    let root = user_dir.join("bodies");
    let mut presets = Vec::new();
    if !metadata(user_dir).is_some_and(|m| m.is_dir())
        || !metadata(&root).is_some_and(|m| m.is_dir())
    {
        return presets;
    }
    let Ok(entries) = fs::read_dir(&root) else {
        return presets;
    };
    let mut names: Vec<_> = entries
        .take(256)
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| simple_name(name))
        .collect();
    names.sort_unstable();
    let mut legacy = 128 * 1024 * 1024_u64;
    let mut remaining = 1024 * 1024 * 1024_u64;
    for name in names {
        if presets.len() == 32 || remaining == 0 {
            break;
        }
        let dir = root.join(&name);
        if !metadata(&dir).is_some_and(|m| m.is_dir()) {
            continue;
        }
        // Before manifests, the picker wrote exactly three meshes. Only
        // body supplies proportions. Never ignore a manifest or orphan map.
        let standalone = fs::read_dir(&dir).is_ok_and(|entries| {
            let mut parts = 0;
            for entry in entries {
                let Ok(entry) = entry else { return false };
                let bit = match entry.file_name().to_str() {
                    Some("body.bmesh") => 1,
                    Some("hands.bmesh") => 2,
                    Some("feet.bmesh") => 4,
                    Some("settings.json") => 8, // Optional private recipe from the legacy picker.
                    _ => return false,
                };
                if parts & bit != 0
                    || !metadata(&entry.path()).is_some_and(|m| {
                        m.is_file() && (1..=MAX_BMESH_BYTES as u64).contains(&m.len())
                    })
                {
                    return false;
                }
                parts |= bit;
            }
            matches!(parts, 1 | 7 | 15)
        });
        if standalone {
            if let Ok(bytes) =
                package::read(&dir.join("body.bmesh"), MAX_BMESH_BYTES as u64, &mut legacy)
            {
                if let Some(scales) = BodyMeshAsset::from_bytes(&bytes)
                    .ok()
                    .and_then(|mesh| fit(&mesh))
                {
                    presets.push(Preset {
                        name,
                        scales,
                        package: None,
                        error: None,
                    });
                }
            }
        } else {
            let preset = match package::verify(&dir, &mut remaining) {
                Ok((scales, package)) => Preset {
                    name,
                    scales,
                    package: Some(package),
                    error: None,
                },
                Err(reason) => Preset {
                    name,
                    scales: [1.; 3],
                    package: None,
                    error: Some(reason),
                },
            };
            presets.push(preset);
        }
    }
    presets
}

#[derive(Default)]
struct Spread {
    weight: f64,
    mean: [f64; 2],
    variance_sum: [f64; 2],
}

impl Spread {
    fn add(&mut self, [x, y, _]: [f32; 3], weight: f64) {
        self.weight += weight;
        for (i, value) in [x, y].into_iter().enumerate() {
            let delta = f64::from(value) - self.mean[i];
            self.mean[i] += delta * weight / self.weight;
            self.variance_sum[i] += weight * delta * (f64::from(value) - self.mean[i]);
        }
    }

    fn radius(&self, arm: bool) -> Option<f64> {
        // Arm abduction changes lateral spread. Use only depth for upper arms.
        let [x, y] = self.variance_sum;
        let sum = if arm { y } else { (x + y) / 2.0 };
        (self.weight >= 3.0 && sum > 0.0).then(|| (sum / self.weight).sqrt())
    }
}

pub(super) fn fit(mesh: &BodyMeshAsset) -> Option<[f32; 3]> {
    let mut regions: [Spread; 5] = Default::default();
    let (mut bottom, mut top) = (f32::INFINITY, f32::NEG_INFINITY);
    for v in &mesh.vertices {
        bottom = bottom.min(v.pos[2]);
        top = top.max(v.pos[2]);
        for (id, weight) in v.bone_ids.into_iter().zip(v.bone_weights) {
            if weight <= 0.0 {
                continue;
            }
            let index = match mesh.bones.get(usize::from(id))?.canonical_bone_id {
                SKEL_SPINE3 => 0,
                SKEL_L_UPPER_ARM => 1,
                SKEL_R_UPPER_ARM => 2,
                SKEL_L_THIGH => 3,
                SKEL_R_THIGH => 4,
                _ => continue,
            };
            regions[index].add(v.pos, weight.into());
        }
    }
    let height = f64::from(top) - f64::from(bottom);
    if height <= 0.0 {
        return None;
    }
    // Heuristic neutral RMS spreads as fractions of neck-to-ankle height.
    // Center each side separately so stance width doesn't inflate limb size.
    let [chest, la, ra, lt, rt] = regions;
    let ratios = [
        chest.radius(false)? / (height * 0.062),
        (la.radius(true)? + ra.radius(true)?) / (2.0 * height * 0.030),
        (lt.radius(false)? + rt.radius(false)?) / (2.0 * height * 0.041),
    ];
    // Smoothly compress large deviations into the native +/-6% envelope.
    Some(ratios.map(|r| (1.0 + 0.06 * ((r - 1.0) * 3.0).tanh()) as f32))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use backlot_stage::{BodyMeshBone, BodyMeshVertex};

    pub(in crate::bodies) fn fixture() -> BodyMeshAsset {
        let bones = [
            SKEL_SPINE3,
            SKEL_L_UPPER_ARM,
            SKEL_R_UPPER_ARM,
            SKEL_L_THIGH,
            SKEL_R_THIGH,
        ]
        .into_iter()
        .map(|canonical_bone_id| BodyMeshBone {
            canonical_bone_id,
            inv_bind_mat4: [
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
            ],
        })
        .collect();
        let mut vertices = Vec::new();
        for (id, r) in [0.062, 0.030, 0.030, 0.041, 0.041].into_iter().enumerate() {
            for pos in [[r, r, 0.], [r, -r, 0.], [-r, r, 1.], [-r, -r, 1.]] {
                vertices.push(BodyMeshVertex {
                    pos,
                    bone_ids: [id as u16, 0, 0, 0],
                    ..Default::default()
                });
            }
        }
        BodyMeshAsset::new(bones, vertices, vec![0, 1, 2], vec![], 1).unwrap()
    }

    #[test]
    fn fit_ignores_uniform_size_and_reacts_to_local_depth() {
        let mut mesh = fixture();
        assert_eq!(fit(&mesh), Some([1.; 3]));
        for v in &mut mesh.vertices {
            v.pos = v.pos.map(|x| x * 2.0);
            if v.bone_ids[0] == 1 {
                v.pos[1] *= 1.4;
            }
        }
        let [chest, arms, thighs] = fit(&mesh).unwrap();
        assert_eq!([chest, thighs], [1., 1.]);
        assert!((1.02..1.06).contains(&arms));
        mesh.vertices.truncate(16);
        assert!(fit(&mesh).is_none());
    }

    #[test]
    fn catalog_skips_corruption_and_invalid_names_and_sorts() {
        let dir = std::env::temp_dir().join(format!(
            "backlot-catalog-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let bytes = fixture().to_bytes();
        for name in ["Z", "Bad", "A 1", "Bad.name"] {
            let folder = dir.join("bodies").join(name);
            fs::create_dir_all(&folder).unwrap();
            let data = if name == "Bad" {
                &bytes[..8]
            } else {
                &bytes[..]
            };
            fs::write(folder.join("body.bmesh"), data).unwrap();
        }
        let old = dir.join("bodies/Z");
        for name in ["hands.bmesh", "feet.bmesh"] {
            fs::write(old.join(name), &bytes).unwrap();
        }
        let presets = load(&dir);
        assert!(presets[1].package.is_none() && presets[1].error.is_none());
        assert_eq!(presets[1].scales, [1.; 3]);
        fs::write(old.join("settings.json"), b"{}").unwrap();
        assert!(load(&dir)[1].error.is_none());
        for extra in ["body-set.json", "body-normal.dds", "extra.txt"] {
            fs::write(old.join(extra), b"invalid").unwrap();
            assert!(load(&dir)[1].error.is_some());
            fs::remove_file(old.join(extra)).unwrap();
        }
        fs::remove_file(old.join("hands.bmesh")).unwrap();
        assert!(load(&dir)[1].error.is_some());
        fs::create_dir(old.join("hands.bmesh")).unwrap();
        assert!(load(&dir)[1].error.is_some());
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(
            presets.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["A 1", "Z"]
        );
        assert_eq!(presets[0].scales, [1.; 3]);
    }

    #[test]
    #[ignore = "requires private BACKLOT_UBE_BODY and BACKLOT_HIMBO_BODY .bmesh paths"]
    fn private_body_fit() {
        let [ube, himbo] = ["BACKLOT_UBE_BODY", "BACKLOT_HIMBO_BODY"].map(|key| {
            let path = std::env::var_os(key).expect(key);
            let mesh = BodyMeshAsset::load_from_file(Path::new(&path)).unwrap();
            let scales = fit(&mesh).unwrap();
            eprintln!("{key} {scales:?}");
            assert!(scales.iter().all(|s| (0.94..1.06).contains(s)));
            scales
        });
        assert!(ube
            .into_iter()
            .zip(himbo)
            .any(|(a, b)| (a - b).abs() > 0.01));
    }
}
