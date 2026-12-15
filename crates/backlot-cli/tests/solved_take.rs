use glam::{Quat, Vec3};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().unwrap()
}

fn index(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}

fn glb(bytes: &[u8]) -> (Value, &[u8]) {
    let word = |i| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!(&bytes[..4], b"glTF");
    assert_eq!((word(4), word(8)), (2, bytes.len()));
    assert_eq!(&bytes[16..20], b"JSON");
    let end = 20 + word(12);
    assert_eq!(&bytes[end + 4..end + 8], b"BIN\0");
    assert_eq!(end + 8 + word(end), bytes.len());
    (
        serde_json::from_slice(&bytes[20..end]).unwrap(),
        &bytes[end + 8..],
    )
}

fn sample<const N: usize>(doc: &Value, bin: &[u8], accessor: &Value, i: usize) -> [f32; N] {
    let a = &doc["accessors"][index(accessor)];
    let view = &doc["bufferViews"][index(&a["bufferView"])];
    assert_eq!(a["componentType"], 5126);
    assert_eq!(a["count"], 192);
    let start = index(&view["byteOffset"]) + i * N * 4;
    std::array::from_fn(|j| {
        let p = start + j * 4;
        f32::from_le_bytes(bin[p..p + 4].try_into().unwrap())
    })
}

fn check_motion(doc: &Value, bin: &[u8], pair: &Value) {
    let meta = &doc["extras"]["backlot"];
    assert_eq!(
        meta["builds"],
        json!([pair["initiator_build"], pair["target_build"]])
    );
    let animation = &doc["animations"][0];
    let channels = list(&animation["channels"]);
    assert_eq!(channels.len(), 88);
    let input = &animation["samplers"][0]["input"];
    let seconds = |i| sample::<1>(doc, bin, input, i)[0];
    assert_eq!(seconds(0), 0.);
    assert!((1..192).all(|i| seconds(i) > seconds(i - 1)));
    assert!((seconds(191) - 191. / 60.).abs() < 1e-5);
    assert!((meta["clip_times_sec"][191].as_f64().unwrap() - 4.).abs() < 1e-4);
    let frames: Vec<_> = list(&pair["keyframes"])
        .iter()
        .filter(|f| f["clip_time_sec"].is_number())
        .collect();
    assert!(frames.len() > 3);
    let nodes = list(&doc["nodes"]);
    for frame in [
        frames[0],
        frames[frames.len() / 2],
        frames[frames.len() - 1],
    ] {
        let i = list(&meta["ticks"])
            .iter()
            .position(|t| *t == frame["tick"])
            .unwrap();
        for (key, field) in [
            ("scene_times_sec", "time_sec"),
            ("clip_times_sec", "clip_time_sec"),
        ] {
            assert!((meta[key][i].as_f64().unwrap() - frame[field].as_f64().unwrap()).abs() < 1e-6);
        }
        let mut world = vec![(Vec3::ZERO, Quat::IDENTITY); nodes.len()];
        for (slot, skin) in list(&doc["skins"]).iter().enumerate() {
            let pose = &frame["poses"][slot];
            let joints = list(&skin["joints"]);
            assert_eq!(joints.len(), 22);
            let canonical = "ROOT Pelvis Spine0 Spine1 Spine2 Spine3 Neck_1 Head L_Clavicle L_UpperArm L_Forearm L_Hand R_Clavicle R_UpperArm R_Forearm R_Hand L_Thigh L_Calf L_Foot R_Thigh R_Calf R_Foot";
            for (joint, name) in joints.iter().zip(canonical.split_whitespace()) {
                let n = index(joint);
                assert_eq!(nodes[n]["name"], format!("SKEL_{name}"));
                let output = |path: &str| {
                    let c = channels
                        .iter()
                        .find(|c| c["target"]["node"] == *joint && c["target"]["path"] == path)
                        .unwrap();
                    let sampler = &animation["samplers"][index(&c["sampler"])];
                    assert_eq!(sampler["input"], *input);
                    &sampler["output"]
                };
                let p = Vec3::from_array(sample(doc, bin, output("translation"), i));
                let q = Quat::from_array(sample(doc, bin, output("rotation"), i));
                let parent = nodes.iter().position(|node| {
                    node["children"]
                        .as_array()
                        .is_some_and(|v| v.contains(joint))
                });
                world[n] = parent.map_or((p, q), |k| (world[k].0 + world[k].1 * p, world[k].1 * q));
                let id = match nodes[n]["name"].as_str().unwrap() {
                    "SKEL_ROOT" => 0,
                    "SKEL_Pelvis" => 11816,
                    "SKEL_Head" => 31086,
                    "SKEL_L_Hand" => 18905,
                    "SKEL_R_Hand" => 57005,
                    "SKEL_R_Foot" => 52301,
                    _ => continue,
                };
                let tf = &list(&pose["bones"]).iter().find(|b| b[0] == id).unwrap()[1];
                let [x, y, z]: [f32; 3] = serde_json::from_value(tf["position"].clone()).unwrap();
                let [a, b, c, d]: [f32; 4] =
                    serde_json::from_value(tf["rotation"].clone()).unwrap();
                assert!(
                    world[n].0.distance(Vec3::new(x, z, -y)) < 2e-5,
                    "tick {i} joint {id}"
                );
                assert!(
                    world[n].1.dot(Quat::from_xyzw(a, c, -b, d)).abs() > 0.999999,
                    "tick {i} joint {id}"
                );
            }
        }
    }
}

#[test]
fn solved_reach_exports_the_selected_pair_even_when_checks_fail() {
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let tmp =
        Scratch(std::env::temp_dir().join(format!("backlot-glb-{}-{id}", std::process::id())));
    let root = &tmp.0;
    let cli = || Command::new(env!("CARGO_BIN_EXE_backlot-cli"));
    assert!(cli()
        .args(["new", "reach", "hello", "--dir"])
        .arg(root)
        .status()
        .unwrap()
        .success());
    let manifest = root.join("hello/manifest.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        original
            .replace("duration_sec = 4.000", "duration_sec = 3.200")
            .replace("rate = 1.0", "rate = 1.25"),
    )
    .unwrap();
    let audit = |file: &str, ok: bool| {
        let mut cmd = cli();
        cmd.current_dir(root)
            .args(["audit", "hello", "--matrix", "fast"])
            .args(["--expect", "hello/expectations.toml", "--fps", "60"])
            .args(["--glb", file, "--glb-pair", "5", "--format", "json"]);
        if ok {
            cmd.args(["--review", "r.html", "--out-report", "full.json"]);
        }
        let out = cmd.output().unwrap();
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.success(), ok, "{result}");
        if !ok {
            assert!(
                list(&result["diagnostics"])
                    .iter()
                    .any(|d| d["code"] == "E1009"),
                "{result}"
            );
        }
        fs::read(root.join(file)).unwrap()
    };
    let data = audit("take.glb", true);
    let (doc, bin) = glb(&data);
    let meta = &doc["extras"]["backlot"];
    assert_eq!(meta["pair_number"], 5);
    assert_eq!(meta["roles"], json!(["initiator", "target"]));
    assert_eq!(meta["passed"], true);
    assert_eq!(list(&meta["ticks"]).len(), 192);
    assert_eq!(list(&doc["animations"]).len(), 1);
    let skins = list(&doc["skins"]);
    assert_eq!(skins.len(), 2);
    let roots = list(&doc["scenes"][0]["nodes"]);
    let mut parents = std::collections::BTreeSet::new();
    for skin in skins {
        let root = &skin["skeleton"];
        let parent = roots
            .iter()
            .find(|id| doc["nodes"][index(id)]["children"] == json!([root]))
            .expect("each armature needs its own scene root");
        assert!(parents.insert(index(parent)));
        assert!(!roots.contains(root));
        assert!(skins.iter().all(|s| !list(&s["joints"]).contains(parent)));
    }
    let meshes: Vec<_> = list(&doc["nodes"])
        .iter()
        .filter(|n| n["skin"].is_number())
        .collect();
    assert_eq!(meshes.len(), 2);
    for node in meshes {
        let attrs = &doc["meshes"][index(&node["mesh"])]["primitives"][0]["attributes"];
        for key in ["POSITION", "NORMAL", "JOINTS_0", "WEIGHTS_0"] {
            assert!(attrs[key].is_number());
        }
    }
    let report: Value = serde_json::from_slice(&fs::read(root.join("full.json")).unwrap()).unwrap();
    check_motion(&doc, bin, &report["scenes"][0]["pairs"][4]);
    let checks = root.join("hello/expectations.toml");
    let source = fs::read_to_string(&checks).unwrap();
    fs::write(
        checks,
        source.replace("offset_m = [-0.12", "offset_m = [-0.20"),
    )
    .unwrap();
    let (failed, _) = glb(&audit("failed.glb", false));
    assert_eq!(failed["extras"]["backlot"]["passed"], false);
}
