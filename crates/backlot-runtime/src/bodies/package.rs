//! Startup validation for skyrim_materials.py v1. No manifest string becomes an OS path.
use super::catalog::{fit, metadata};
use backlot_stage::{BodyMeshAsset, MAX_BMESH_BYTES};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};

#[derive(Debug, Clone)]
pub(super) struct Package {
    pub identity: std::sync::Arc<str>,
    pub summary: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u8,
    sex: String,
    weight: serde_json::Value,
    skeleton_sha256: String,
    meters_per_unit: f64,
    uv_origin: String,
    mode: String,
    parts: Parts,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parts {
    body: Part,
    hands: Part,
    feet: Part,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    file: String,
    sha256: String,
    source_sha256: String,
    shape: String,
    material_ids: Vec<u8>,
    tangent_faces: Faces,
    bind_sha256: String,
    shader_slots: Vec<String>,
    normal_space: String,
    textures: Maps,
}
#[derive(Deserialize, Default, PartialEq)]
#[serde(deny_unknown_fields)]
struct Faces {
    positive: usize,
    negative: usize,
    degenerate: usize,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Maps {
    diffuse: Map,
    normal: Map,
    subsurface: Map,
    specular: Map,
}
#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "lowercase", deny_unknown_fields)]
enum Map {
    Neutral {
        source: serde_json::Value,
    },
    Resolved {
        source: String,
        file: String,
        sha256: String,
        width: u32,
        height: u32,
        levels: u32,
        format: String,
    },
}

pub(super) fn valid_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn reference(s: &str) -> bool {
    s.is_empty()
        || (s.len() <= 512
            && s.to_ascii_lowercase().ends_with(".dds")
            && !s.chars().any(|c| c.is_control() || "<>:\"|?*".contains(c))
            && s.split(['/', '\\']).all(|v| {
                let stem = v
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .trim_end()
                    .to_ascii_uppercase();
                !v.is_empty()
                    && !v.ends_with([' ', '.'])
                    && !matches!(
                        stem.as_str(),
                        "AUX" | "CON" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
                    )
                    && !((stem.starts_with("COM") || stem.starts_with("LPT"))
                        && stem.len() == 4
                        && stem.as_bytes()[3].is_ascii_digit())
            }))
}

// Charge the aggregate budget before any reads, even if validation later fails.
pub(super) fn open(path: &Path, limit: u64, budget: &mut u64) -> Result<(File, u64), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let len = metadata(path)
        .filter(|m| m.is_file())
        .ok_or_else(|| format!("Missing or unsafe {name}"))?
        .len();
    if len == 0 || len > limit {
        return Err(format!("Invalid size {name}"));
    }
    *budget = budget.checked_sub(len).ok_or("Catalog size limit")?;
    Ok((
        File::open(path).map_err(|_| format!("Cannot read {name}"))?,
        len,
    ))
}

pub(super) fn read(path: &Path, limit: u64, budget: &mut u64) -> Result<Vec<u8>, String> {
    let (file, len) = open(path, limit, budget)?;
    let mut data = Vec::with_capacity(len as usize);
    if file.take(len + 1).read_to_end(&mut data).ok() != Some(len as usize) {
        return Err("File changed during read".into());
    }
    Ok(data)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for byte in bytes {
        write!(out, "{byte:02x}").unwrap();
    }
    out
}

fn digest(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

// Match json.dumps(decoded["bones"]) including Python's padded exponent.
fn bind_hash(mesh: &BodyMeshAsset) -> String {
    let rows = mesh
        .bones
        .iter()
        .map(|bone| {
            let matrix = bone.inv_bind_mat4.map(|v| {
                let s = serde_json::to_string(&f64::from(v)).unwrap();
                if let Some((m, e)) = s.split_once('e') {
                    format!("{m}e{:+03}", e.parse::<i32>().unwrap())
                } else {
                    s
                }
            });
            format!("[{}, [{}]]", bone.canonical_bone_id, matrix.join(", "))
        })
        .collect::<Vec<_>>();
    digest(format!("[{}]", rows.join(", ")).as_bytes())
}

fn surface(mesh: &BodyMeshAsset, part: &Part) -> bool {
    let ids = mesh
        .vertices
        .iter()
        .map(|v| v.material_id)
        .collect::<BTreeSet<_>>();
    let bones = mesh
        .bones
        .iter()
        .map(|b| b.canonical_bone_id)
        .collect::<BTreeSet<_>>();
    if bones.len() != mesh.bones.len()
        || !ids.into_iter().eq(part.material_ids.iter().copied())
        || mesh
            .vertices
            .iter()
            .any(|v| (v.bone_weights.iter().copied().map(f64::from).sum::<f64>() - 1.).abs() > 1e-6)
        || bind_hash(mesh) != part.bind_sha256
    {
        return false;
    }
    let mut faces = Faces::default();
    for tri in mesh.indices.as_chunks::<3>().0 {
        let [[x, y], [u, v], [a, b]] = tri.map(|i| mesh.vertices[i as usize].uv.map(f64::from));
        let det = (u - x) * (b - y) - (v - y) * (a - x);
        if det > 0. {
            faces.positive += 1
        } else if det < 0. {
            faces.negative += 1
        } else {
            faces.degenerate += 1
        }
    }
    faces == part.tangent_faces
}

fn dds(data: &[u8], len: u64, width: u32, height: u32, levels: u32, format: &str) -> bool {
    if data.len() < 128 || &data[..4] != b"DDS " {
        return false;
    }
    let word = |i: usize| u32::from_le_bytes(data[i..i + 4].try_into().unwrap());
    let flags = word(8);
    let caps = word(108);
    if word(4) != 124
        || flags & 0x1007 != 0x1007
        || word(76) != 32
        || word(80) & 4 == 0
        || caps & 0x1000 == 0
        || word(112) != 0
        || word(24) > 1
        || word(12) != height
        || word(16) != width
        || width.min(height) == 0
        || width.max(height) > 8192
        || word(28).max(1) != levels
        || levels > 32 - width.max(height).leading_zeros()
        || (levels > 1 && (flags & 0x20000 == 0 || caps & 0x400008 != 0x400008))
    {
        return false;
    }
    let mut size = 128;
    let fmt = match &data[84..88] {
        b"DXT1" => "BC1",
        b"DXT3" => "BC2",
        b"DXT5" => "BC3",
        b"ATI1" => "BC4",
        b"ATI2" | b"BC5U" => "BC5",
        b"DX10" if data.len() >= 148 && word(132) == 3 && word(136) == 0 && word(140) == 1 => {
            size = 148;
            match word(128) {
                71 => "BC1",
                72 => "BC1_sRGB",
                74 => "BC2",
                75 => "BC2_sRGB",
                77 => "BC3",
                78 => "BC3_sRGB",
                80 => "BC4",
                83 => "BC5",
                98 => "BC7",
                99 => "BC7_sRGB",
                _ => return false,
            }
        }
        _ => return false,
    };
    let block = if fmt.starts_with("BC1") || fmt == "BC4" {
        8
    } else {
        16
    };
    for level in 0..levels {
        let bytes =
            (width >> level).max(1).div_ceil(4) * (height >> level).max(1).div_ceil(4) * block;
        if level == 0 && flags & 0x80000 != 0 && word(20) != bytes {
            return false;
        }
        size += bytes;
    }
    fmt == format && u64::from(size) == len
}

fn check_dds(path: &Path, map: &Map, budget: &mut u64) -> Result<bool, String> {
    let Map::Resolved {
        width,
        height,
        levels,
        format,
        sha256,
        ..
    } = map
    else {
        return Ok(false);
    };
    let (file, len) = open(path, 96 << 20, budget)?;
    let mut stream = file.take(len + 1);
    let mut header = [0; 148];
    let head = &mut header[..(len as usize).min(148)];
    if stream.read_exact(head).is_err() || !dds(head, len, *width, *height, *levels, format) {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    hash.update(&*head);
    let mut buf = vec![0; 128 * 1024];
    let mut total = head.len() as u64;
    loop {
        let n = stream.read(&mut buf).map_err(|_| "DDS read error")?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        total += n as u64;
    }
    Ok(total == len && hex(&hash.finalize()) == *sha256)
}

pub(super) fn verify(dir: &Path, budget: &mut u64) -> Result<([f32; 3], Package), String> {
    let bytes = read(&dir.join("body-set.json"), 128 << 10, budget)?;
    let m: Manifest = serde_json::from_slice(&bytes).map_err(|_| "Rebuild body-set.json")?;
    if m.schema_version != 1
        || !matches!(m.sex.as_str(), "male" | "female")
        || !valid_digest(&m.skeleton_sha256)
        || m.meters_per_unit <= 0.
        || m.uv_origin != "top-left"
        || !matches!(m.mode.as_str(), "neutral" | "textured")
    {
        return Err("Invalid body-set profile".into());
    }
    let weight = match m.weight.as_u64() {
        Some(0) => "0",
        Some(1) => "1",
        None if m.weight.is_null() => "?",
        _ => return Err("Invalid weight".into()),
    };
    let mut scales = None;
    let mut maps = 0;
    let mut materials = 0;
    for (role, p) in [
        ("body", m.parts.body),
        ("hands", m.parts.hands),
        ("feet", m.parts.feet),
    ] {
        let name = format!("{role}.bmesh");
        if p.file != name
            || !valid_digest(&p.source_sha256)
            || p.shape.trim().is_empty()
            || !matches!(
                (p.shader_slots.len(), p.normal_space.as_str()),
                (0, "none") | (9, "model" | "tangent")
            )
            || !p.shader_slots.iter().all(|s| reference(s))
        {
            return Err(format!("Invalid {role} profile"));
        }
        let data = read(&dir.join(&name), MAX_BMESH_BYTES as u64, budget)?;
        if digest(&data) != p.sha256 {
            return Err(format!("Changed {name}"));
        }
        let mesh = BodyMeshAsset::from_bytes(&data).map_err(|_| format!("Invalid {name}"))?;
        if !surface(&mesh, &p) {
            return Err(format!("Changed {role} surface"));
        }
        if role == "body" {
            scales = fit(&mesh)
        }
        materials += p.material_ids.len();
        for (semantic, slot, map) in [
            ("diffuse", 0, p.textures.diffuse),
            ("normal", 1, p.textures.normal),
            ("subsurface", 2, p.textures.subsurface),
            ("specular", 7, p.textures.specular),
        ] {
            let source = p.shader_slots.get(slot).filter(|s| !s.is_empty());
            let filename = format!("{role}-{semantic}.dds");
            let valid = match &map {
                Map::Neutral { source: s } => {
                    (m.mode == "neutral" || (slot != 0 && source.is_none()))
                        && *s == serde_json::json!(source)
                        && matches!(std::fs::symlink_metadata(dir.join(&filename)),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
                }
                Map::Resolved {
                    source: s, file, ..
                } => {
                    maps += 1;
                    m.mode == "textured"
                        && source == Some(s)
                        && *file == filename
                        && check_dds(&dir.join(&filename), &map, budget)?
                }
            };
            if !valid {
                return Err(format!("Check {filename}"));
            }
        }
    }
    Ok((
        scales.ok_or("Cannot fit body")?,
        Package {
            identity: digest(&bytes).into(),
            summary: format!(
                "{} W{weight} | {materials} mats | {maps} maps, {} neutral",
                m.sex,
                12 - maps
            ),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires BACKLOT_PRIVATE_SETS containing three converted packages"]
    fn private_sets() {
        let root = std::path::PathBuf::from(std::env::var_os("BACKLOT_PRIVATE_SETS").unwrap());
        let mut budget = 1 << 30;
        for name in ["UBE", "HIMBO0-TNG", "HIMBO1-TNG"] {
            let (_, pkg) = verify(&root.join(name), &mut budget).unwrap();
            assert!(pkg.summary.contains("maps"));
        }
    }

    #[test]
    fn checked_maps_surfaces_and_orphans() {
        use serde_json::json;
        use std::fs;
        let root = std::env::temp_dir().join(format!("backlot-maps-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = root.join("bodies/A");
        fs::create_dir_all(&dir).unwrap();
        let mesh = super::super::catalog::tests::fixture();
        let bytes = mesh.to_bytes();
        let mut data = vec![0u8; 136];
        data[..4].copy_from_slice(b"DDS ");
        data[84..88].copy_from_slice(b"DXT1");
        for (idx, val) in [
            (4, 124u32),
            (8, 0x1007),
            (12, 4),
            (16, 4),
            (76, 32),
            (80, 4),
            (108, 0x1000),
        ] {
            data[idx..idx + 4].copy_from_slice(&val.to_le_bytes());
        }
        let mut manifest = json!({"schema_version":1,"sex":"female","weight":0,"skeleton_sha256":digest(b"rig"),"meters_per_unit":0.01,"uv_origin":"top-left","mode":"textured","parts":{}});
        let neutral = json!({"status":"neutral","source":null});
        for role in ["body", "hands", "feet"] {
            let file = format!("{role}.bmesh");
            let map = format!("{role}-diffuse.dds");
            fs::write(dir.join(&file), &bytes).unwrap();
            fs::write(dir.join(&map), &data).unwrap();
            manifest["parts"][role] = json!({
                "file":file,"sha256":digest(&bytes),"source_sha256":digest(b"source"),"shape":role,
                "material_ids":[0],"tangent_faces":{"positive":0,"negative":0,"degenerate":1},"bind_sha256":bind_hash(&mesh),
                "shader_slots":["skin.dds","","","","","","","",""],"normal_space":"model",
                "textures":{"diffuse":{"source":"skin.dds","status":"resolved","file":map,"sha256":digest(&data),"width":4,"height":4,"levels":1,"format":"BC1"},
                "normal":neutral,"specular":neutral,"subsurface":neutral}
            });
        }
        let path = dir.join("body-set.json");
        let write =
            |m: &serde_json::Value| fs::write(&path, serde_json::to_vec(m).unwrap()).unwrap();
        write(&manifest);
        let (_, pkg) = verify(&dir, &mut (1 << 20)).unwrap();
        assert!(pkg.summary.contains("3 maps, 9 neutral"));
        assert!(verify(&dir, &mut 128).is_err());
        for (key, value) in [
            ("/parts/body/material_ids", json!([1])),
            ("/parts/hands/bind_sha256", json!(digest(b"wrong"))),
            ("/parts/feet/file", json!("../feet.bmesh")),
            (
                "/parts/hands/textures/diffuse/file",
                json!("body-diffuse.dds"),
            ),
            ("/parts/body/shader_slots/0", json!("../bad.dds")),
            ("/parts/body/textures/diffuse/width", json!(1)),
            (
                "/parts/body/textures/normal",
                json!({"status":"neutral","source":null,"file":"stale.dds"}),
            ),
            ("/schema_version", json!(2)),
            ("/weight", json!(2)),
        ] {
            let mut broken = manifest.clone();
            *broken.pointer_mut(key).unwrap() = value;
            write(&broken);
            assert!(verify(&dir, &mut (1 << 20)).is_err(), "{key}");
        }
        write(&manifest);
        data[135] = 1;
        fs::write(dir.join("hands-diffuse.dds"), data).unwrap();
        assert!(verify(&dir, &mut (1 << 20)).is_err());
        fs::remove_file(dir.join("hands-diffuse.dds")).unwrap();
        assert!(verify(&dir, &mut (1 << 20)).is_err());
        fs::remove_file(path).unwrap();
        let catalog = super::super::catalog::load(&root);
        assert!(catalog[0].error.as_ref().unwrap().contains("body-set.json"));
        fs::remove_dir_all(root).unwrap();
    }
}
