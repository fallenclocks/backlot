use backlot_bridge::bones::SKEL_HEAD;
use backlot_stage::{
    bclip::{Bclip, BclipFlags},
    load_packs_quarantined,
};
use glam::Quat;
use std::{fs, process::Command};

#[test]
fn pair_scaffold_generates_two_non_looping_takes_and_fixed_checks() {
    let root = std::env::temp_dir().join(format!(
        "backlot_pair_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let generate = || {
        Command::new(env!("CARGO_BIN_EXE_backlot-cli"))
            .args(["new", "pair", "hello", "--dir"])
            .arg(&root)
            .args(["--format", "json"])
            .output()
            .unwrap()
    };
    let result = generate();
    assert!(result.status.success(), "{result:?}");
    let response: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(response["ok"], true);
    let files = &response["diagnostics"].as_array().unwrap()[1..];
    assert_eq!(files.len(), 7);
    for file in files {
        assert!(std::path::Path::new(file["path"].as_str().unwrap()).is_file());
    }
    let dir = root.join("hello");
    let readme = fs::read_to_string(dir.join("README.md")).unwrap();
    assert!(readme.contains(
        "backlot-cli audit . --expect expectations.toml --review review.html --matrix full --fps 60 --format json"
    ));
    let packs = load_packs_quarantined(&dir).unwrap();
    assert_eq!(packs.loaded.packs.len(), 1);
    let pack = &packs.loaded.packs[0];
    assert_eq!(pack.pack.id, "mod.hello");
    assert_eq!(pack.scenes[0].id, "turn_and_nod");
    let checks: toml::Value =
        toml::from_str(&fs::read_to_string(dir.join("expectations.toml")).unwrap()).unwrap();
    assert_eq!(checks["pack_id"].as_str(), Some("mod.hello"));
    assert_eq!(checks["rotation"].as_array().unwrap().len(), 6);
    assert_eq!(checks["plant"].as_array().unwrap().len(), 4);
    for (role, angles) in [("initiator", [35f32, 0., 8.]), ("target", [0., 22., -6.])] {
        let clip =
            Bclip::load_from_file(&dir.join(format!("clips/turn_and_nod_{role}.bclip"))).unwrap();
        assert_eq!(
            (
                clip.header.frame_count,
                clip.header.fps,
                clip.header.duration_ms
            ),
            (121, 30, 4000)
        );
        assert!(!clip.header.flags.contains(BclipFlags::LOOPING));
        for (time, degrees) in [1., 3., 4.].into_iter().zip(angles) {
            let head = clip
                .sample(time)
                .bone_poses
                .into_iter()
                .find(|p| p.bone_id == SKEL_HEAD)
                .unwrap();
            let expected = if role == "target" {
                Quat::from_rotation_x(degrees.to_radians())
            } else {
                Quat::from_rotation_z(degrees.to_radians())
            };
            assert!(
                Quat::from_array(head.local_rotation.unwrap())
                    .angle_between(expected)
                    .abs()
                    < 0.002
            );
        }
    }
    check_edit(&dir);
    fs::write(dir.join("README.md"), "my changes").unwrap();
    assert!(!generate().status.success());
    assert_eq!(
        fs::read_to_string(dir.join("README.md")).unwrap(),
        "my changes"
    );
    fs::remove_dir_all(root).unwrap();
}

fn check_edit(dir: &std::path::Path) {
    let input = dir.join("clips/turn_and_nod_initiator.bclip");
    let other = dir.join("clips/turn_and_nod_target.bclip");
    let checks = dir.join("expectations.toml");
    let keys = dir.join("keys/initiator.toml");
    let source = fs::read_to_string(&keys).unwrap();
    let original = fs::read(&input).unwrap();
    let untouched = fs::read(&other).unwrap();
    let expected = fs::read(&checks).unwrap();
    let run = |keys: &std::path::Path, out: &std::path::Path, ok: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_backlot-cli"))
            .arg("key-clip")
            .arg(&input)
            .arg("--keys")
            .arg(keys)
            .arg("--out")
            .arg(out)
            .args(["--format", "json"])
            .output()
            .unwrap();
        assert_eq!(result.status.success(), ok, "{result:?}");
        let json: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(json["ok"], ok);
        let diag = &json["diagnostics"][0];
        assert!(diag["path"].is_string());
        assert!(diag["message"].as_str().unwrap().len() > 10);
    };
    let bake = |out: &std::path::Path, ok| run(&keys, out, ok);
    let collision = dir.join("collision.bclip");
    let key_backup = backlot_bridge::backup_path_for(&collision);
    fs::write(&collision, &original).unwrap();
    fs::write(&key_backup, &source).unwrap();
    run(&key_backup, &collision, false);
    assert_eq!(fs::read_to_string(key_backup).unwrap(), source);
    assert_eq!(fs::read(collision).unwrap(), original);
    bake(&checks, false);
    bake(&keys, false);
    assert_eq!(fs::read_to_string(&keys).unwrap(), source);
    fs::write(&keys, source.replace("35.0", "20.0")).unwrap();
    bake(&input, true);
    let backup = backlot_bridge::backup_path_for(&input);
    assert_eq!(fs::read(&backup).unwrap(), original);
    let edited = fs::read(&input).unwrap();
    let mut changed = Bclip::from_bytes(&edited).unwrap();
    let before = Bclip::from_bytes(&original).unwrap();
    let index = before
        .tracks
        .iter()
        .position(|t| t.bone_id == SKEL_HEAD)
        .unwrap();
    let rotations = changed.tracks[index].rotations.as_ref().unwrap();
    for (frame, angle) in [(30, 20f32), (60, 0.), (120, 8.)] {
        assert!(
            Quat::from_array(rotations[frame])
                .angle_between(Quat::from_rotation_z(angle.to_radians()))
                .abs()
                < 0.002
        );
    }
    changed.tracks[index]
        .rotations
        .clone_from(&before.tracks[index].rotations);
    assert_eq!(changed, before);
    assert_eq!(fs::read(&checks).unwrap(), expected);
    assert_eq!(fs::read(&other).unwrap(), untouched);
    for invalid in [
        source.replace("35.0", "nan"),
        source.replace("120", "119"),
        source.replace("frame = 30", "frame = 0"),
        source.replace("SKEL_Head", "unknown"),
        source.replace("smooth", "spline"),
        source.replace("schema_version", "unknown"),
        format!("{source}\n[[rotation]]\nbone = 'SKEL_Head'\nkeys = []"),
    ] {
        fs::write(&keys, invalid).unwrap();
        bake(&input, false);
        assert_eq!(fs::read(&input).unwrap(), edited);
        assert_eq!(fs::read(&backup).unwrap(), original);
    }
    fs::write(
        &keys,
        r#"schema_version = 1
[[rotation]]
bone = "SKEL_Head"
interpolation = "linear"
keys = [
    { frame = 0, degrees_xyz = [0.0, 0.0, 170.0] },
    { frame = 120, degrees_xyz = [0.0, 0.0, -170.0] },
]
"#,
    )
    .unwrap();
    let out = dir.join("arc.bclip");
    bake(&out, true);
    let arc = Bclip::load_from_file(&out).unwrap();
    let q = Quat::from_array(arc.tracks[index].rotations.as_ref().unwrap()[30]);
    assert!(
        q.angle_between(Quat::from_rotation_z(175f32.to_radians()))
            .abs()
            < 0.002
    );
    assert_eq!(fs::read(&input).unwrap(), edited);
}

#[test]
fn reach_scaffold_fits_all_builds_and_exposes_unfitted_misses() {
    let root = std::env::temp_dir().join(format!(
        "backlot_reach_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let generate = || {
        Command::new(env!("CARGO_BIN_EXE_backlot-cli"))
            .args(["new", "reach", "Demo.reach-42", "--dir"])
            .arg(&root)
            .args(["--format", "json"])
            .output()
            .unwrap()
    };
    let result = generate();
    assert!(result.status.success(), "{result:?}");
    let response: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let files = &response["diagnostics"].as_array().unwrap()[1..];
    assert_eq!(files.len(), 7);
    let dir = root.join("demo.reach-42");
    let copy = root.join("before");
    for file in files {
        let src = std::path::Path::new(file["path"].as_str().unwrap());
        let dst = copy.join(src.strip_prefix(&dir).unwrap());
        fs::create_dir_all(dst.parent().unwrap()).unwrap();
        fs::copy(src, dst).unwrap();
    }
    let packs = load_packs_quarantined(&dir).unwrap();
    assert!(packs.quarantined.is_empty(), "{:?}", packs.quarantined);
    assert!(matches!(packs.loaded.packs.as_slice(), [pack]
        if pack.pack.id == "demo.reach-42"
            && matches!(pack.scenes.as_slice(), [scene] if scene.id == "paired_reach")));
    for role in ["initiator", "target"] {
        assert!(dir
            .join(format!("clips/paired_reach_{role}.bclip"))
            .is_file());
    }
    let manifest = copy.join("manifest.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    let (stock, _) = text.split_once("[scenes.nodes.paired_hands]").unwrap();
    fs::write(manifest, stock).unwrap();
    let audit = |path: &std::path::Path, ok: bool| {
        let output = Command::new(env!("CARGO_BIN_EXE_backlot-cli"))
            .current_dir(path)
            .args([
                "audit",
                ".",
                "--expect",
                "expectations.toml",
                "--matrix",
                "full",
                "--fps",
                "60",
                "--stage1-ik",
                "--metrics-only",
                "--out-report",
                "metrics.json",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.success(), ok, "{output:?}");
        let report: serde_json::Value =
            serde_json::from_slice(&fs::read(path.join("metrics.json")).unwrap()).unwrap();
        assert_eq!(report["stage1_ik_layer"], true);
        let pairs = report["scenes"][0]["pairs"].as_array().unwrap();
        assert_eq!(pairs.len(), 25);
        let mut misses = 0;
        for pair in pairs {
            let checks = pair["motion_checks"].as_array().unwrap();
            assert_eq!(checks.len(), 11);
            if ok {
                assert_eq!(pair["passed"], true);
                assert!(checks.iter().all(|c| c["passed"] == true));
            }
            misses += checks
                .iter()
                .filter(|c| c["id"] == "palm_markers" && c["passed"] == false)
                .count();
        }
        assert_eq!(misses == 0, ok);
    };
    audit(&dir, true);
    audit(&copy, false);
    fs::write(dir.join("README.md"), "my changes").unwrap();
    assert!(!generate().status.success());
    assert_eq!(
        fs::read_to_string(dir.join("README.md")).unwrap(),
        "my changes"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn pair_starters_validate_pack_ids_before_writing() {
    let root = std::env::temp_dir().join(format!(
        "backlot_pair_ids_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    for template in ["pair", "reach"] {
        let parent = root.join(template);
        let generate = |name: &str| {
            Command::new(env!("CARGO_BIN_EXE_backlot-cli"))
                .args(["new", template, name, "--dir"])
                .arg(&parent)
                .args(["--format", "json"])
                .output()
                .unwrap()
        };
        for name in ["my_pack", "demo.bad_id", "demo..bad", ".bad", "bad."] {
            let result = generate(name);
            assert!(!result.status.success(), "{template} accepted {name}");
            assert!(!parent.exists(), "{template} wrote files for {name}");
            let response: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(response["diagnostics"][0]["code"], "E0911");
            if name.contains('_') {
                assert!(response["diagnostics"][0]["message"]
                    .as_str()
                    .unwrap()
                    .contains("hyphen"));
            }
        }
        let result = generate("Studio.Example.take-02");
        assert!(result.status.success(), "{result:?}");
        let packs = load_packs_quarantined(&parent.join("studio.example.take-02")).unwrap();
        assert!(packs.quarantined.is_empty(), "{:?}", packs.quarantined);
        assert!(
            matches!(packs.loaded.packs.as_slice(), [pack] if pack.pack.id == "studio.example.take-02")
        );
    }
    fs::remove_dir_all(root).unwrap();
}
