use backlot_bridge::bones::{SKEL_HEAD, SKEL_PELVIS};
use backlot_stage::bclip::Bclip;
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_backlot-cli"))
}

fn run(command: &mut Command, error: Option<&str>) {
    let out = command.args(["--format", "json"]).output().unwrap();
    let report: Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"));
    assert_eq!(out.status.success(), error.is_none(), "{report}");
    assert_eq!(report["ok"], error.is_none(), "{report}");
    if let Some(code) = error {
        assert!(
            report["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == code),
            "{report}"
        );
    }
}

fn audit(root: &Path, name: &str, fps: u64, corrupt: bool) -> Value {
    let pack = root.join("hello");
    let path = root.join(format!("{name}-{fps}.html"));
    let command = || {
        let mut cmd = cli();
        cmd.arg("audit")
            .arg(&pack)
            .args(["--matrix", "fast", "--fps", &fps.to_string()]);
        cmd
    };
    if corrupt {
        // Both mutations evade the ordinary collision audit.
        run(&mut command(), None);
    }
    run(
        command()
            .arg("--expect")
            .arg(pack.join("expectations.toml"))
            .arg("--review")
            .arg(&path),
        corrupt.then_some("E1009"),
    );
    let html = fs::read_to_string(path).unwrap();
    let data = html
        .split_once(r#"<script id="data" type="application/json">"#)
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    let review: Value = serde_json::from_str(data).unwrap();
    assert_eq!(review["fps"], fps);
    let pairs = &review["scenes"][0]["pairs"];
    let mut builds = BTreeSet::new();
    assert_eq!(pairs.as_array().unwrap().len(), 7);
    for pair in pairs.as_array().unwrap() {
        assert!(builds.insert((pair["a"].as_str().unwrap(), pair["b"].as_str().unwrap())));
        assert_eq!(pair["passed"], !corrupt);
    }
    review
}

fn witness<'a>(pair: &'a Value, check: &Value) -> &'a Value {
    let time = check["at_sec"].as_f64().unwrap();
    assert!(time > 0.0 && time <= 4.0);
    assert!(check["measured"].as_f64().unwrap().is_finite());
    let tick = check["tick"].as_u64().unwrap();
    let frame = pair["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["tick"] == tick)
        .unwrap();
    assert_eq!(frame["clip"], check["at_sec"]);
    frame
}

fn head(clip: &mut Bclip) -> &mut Vec<[f32; 4]> {
    clip.tracks
        .iter_mut()
        .find(|t| t.bone_id == SKEL_HEAD)
        .unwrap()
        .rotations
        .as_mut()
        .unwrap()
}

fn starter() -> Scratch {
    let path = std::env::temp_dir().join(format!(
        "backlot-motion-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&path).unwrap();
    let root = Scratch(path);
    run(
        cli().args(["new", "pair", "hello", "--dir"]).arg(&root.0),
        None,
    );
    root
}

#[test]
fn tonic_care_rejects_swapped_clips_and_sliding_feet() {
    let scene = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../showcase/phase1-pocs/tonic-care");
    let source = scene.join("packs/backlot.poc.tonic-care");
    let root = Scratch(std::env::temp_dir().join(format!(
        "backlot-tonic-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    )));
    let pack = root.0.join("backlot.poc.tonic-care");
    fs::create_dir_all(pack.join("clips")).unwrap();
    let manifest = fs::read_to_string(source.join("manifest.toml")).unwrap();
    let [a, b] = ["initiator", "target"].map(|role| {
        let path = format!("clips/backlot_tonic_{role}.bclip");
        fs::copy(source.join(&path), pack.join(&path)).unwrap();
        pack.join(path)
    });
    let unaligned = manifest.replace("pair_align_facing = true", "pair_align_facing = false");
    fs::write(pack.join("manifest.toml"), unaligned).unwrap();
    run(
        cli()
            .arg("audit")
            .arg(&pack)
            .arg("--expect")
            .arg(scene.join("expectations.toml")),
        Some("E1010"),
    );
    fs::write(pack.join("manifest.toml"), manifest).unwrap();
    let audit = |name: &str, failure: Option<&str>| {
        let path = root.0.join(format!("{name}.json"));
        let out = cli()
            .arg("audit")
            .arg(&pack)
            .arg("--expect")
            .arg(scene.join("expectations.toml"))
            .args([
                "--matrix",
                "full",
                "--fps",
                "60",
                "--metrics-only",
                "--out-report",
            ])
            .arg(&path)
            .args(["--format", "json"])
            .output()
            .unwrap();
        let status: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.success(), failure.is_none(), "{status}");
        assert_eq!(status["ok"], failure.is_none(), "{status}");
        let motion_error = status["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "E1009");
        assert_eq!(motion_error, failure.is_some(), "{status}");
        let report: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let pairs = report["scenes"][0]["pairs"].as_array().unwrap();
        assert_eq!(pairs.len(), 25);
        assert_eq!(
            report["passed_pairs"],
            if failure.is_none() { 25 } else { 0 }
        );
        for pair in pairs {
            let checks = pair["motion_checks"].as_array().unwrap();
            assert_eq!(checks.len(), 8);
            let exceeds = |c: &Value| {
                c["passed"] == false
                    && c["measured"].as_f64().unwrap() > c["threshold"].as_f64().unwrap()
            };
            if let Some(kind) = failure {
                assert_eq!(pair["passed"], false);
                let mut failures = checks.iter().filter(|c| c["kind"] == kind && exceeds(c));
                if kind == "rotation" {
                    let roles: BTreeSet<_> =
                        failures.map(|c| c["role"].as_str().unwrap()).collect();
                    assert_eq!(roles, BTreeSet::from(["initiator", "target"]), "{checks:?}");
                } else {
                    // Foot planting compensates for most of the injected root motion.
                    // The residual must still exceed the unchanged clean plant limit.
                    assert!(failures.any(|c| c["role"] == "initiator"), "{checks:?}");
                }
            } else {
                assert_eq!(pair["passed"], true, "{pair}");
                assert!(checks.iter().all(|c| c["passed"] == true), "{checks:?}");
            }
        }
    };
    audit("clean", None);

    let original_b = fs::read(&b).unwrap();
    let mut giver = Bclip::load_from_file(&a).unwrap();
    fs::copy(&a, &b).unwrap();
    fs::write(&a, &original_b).unwrap();
    audit("swapped", Some("rotation"));

    fs::write(&b, original_b).unwrap();
    // Root motion stores per-frame deltas. Move 50 x 2 mm, then return.
    let motion = giver.root_motion.as_mut().unwrap();
    for i in 0..50 {
        motion[65 + i].delta_m[0] += 0.002;
        motion[125 + i].delta_m[0] -= 0.002;
    }
    fs::write(a, giver.try_to_bytes().unwrap()).unwrap();
    audit("slide", Some("plant"));
}

#[test]
fn paired_motion_checks_and_review_follow_the_authored_tracks() {
    let root = starter();
    for fps in [30, 60, 120] {
        let review = audit(&root.0, "clean", fps, false);
        for pair in review["scenes"][0]["pairs"].as_array().unwrap() {
            let checks = pair["checks"].as_array().unwrap();
            assert_eq!(checks.len(), 10);
            let mut ends = BTreeSet::new();
            let mut feet = BTreeSet::new();
            for check in checks {
                assert_eq!(check["passed"], true, "{check}");
                let frame = witness(pair, check);
                let id = check["id"].as_str().unwrap();
                match check["kind"].as_str().unwrap() {
                    "rotation" => {
                        assert_eq!(check["sample_count"], 1);
                        if check["at_sec"].as_f64() == Some(4.0) {
                            assert_eq!(frame["actors"].as_array().unwrap().len(), 2);
                            ends.insert(id);
                        }
                    }
                    "plant" => {
                        assert_eq!(check["sample_count"], fps * 4);
                        feet.insert(id);
                    }
                    _ => panic!("{check}"),
                }
            }
            assert_eq!(
                ends,
                BTreeSet::from(["initiator_head_4s", "target_head_4s"])
            );
            assert_eq!(feet.len(), 4);
        }
    }

    let [a, b] = ["initiator", "target"].map(|role| {
        root.0
            .join(format!("hello/clips/turn_and_nod_{role}.bclip"))
    });
    let original_a = fs::read(&a).unwrap();
    let original_b = fs::read(&b).unwrap();
    let mut first = Bclip::load_from_file(&a).unwrap();
    let mut second = Bclip::load_from_file(&b).unwrap();
    std::mem::swap(head(&mut first), head(&mut second));
    fs::write(&a, first.try_to_bytes().unwrap()).unwrap();
    fs::write(&b, second.try_to_bytes().unwrap()).unwrap();
    let swapped = audit(&root.0, "swapped", 60, true);
    for pair in swapped["scenes"][0]["pairs"].as_array().unwrap() {
        let checks = pair["checks"].as_array().unwrap();
        assert_eq!(
            checks
                .iter()
                .filter(|c| c["kind"] == "rotation" && c["passed"] == false)
                .count(),
            6
        );
    }

    fs::write(&a, original_a).unwrap();
    fs::write(&b, original_b).unwrap();
    let mut first = Bclip::load_from_file(&a).unwrap();
    let keys = first
        .tracks
        .iter_mut()
        .find(|t| t.bone_id == SKEL_PELVIS)
        .unwrap()
        .translations
        .as_mut()
        .unwrap();
    assert_eq!(keys.len(), 121);
    for (i, key) in keys.iter_mut().enumerate() {
        key[0] += 0.10 * (1.0 - (i as f32 - 60.0).abs() / 60.0);
    }
    fs::write(&a, first.try_to_bytes().unwrap()).unwrap();
    let slide = audit(&root.0, "slide", 60, true);
    for pair in slide["scenes"][0]["pairs"].as_array().unwrap() {
        let actor = pair["roles"]
            .as_array()
            .unwrap()
            .iter()
            .position(|r| r == "initiator")
            .unwrap();
        let checks = pair["checks"].as_array().unwrap();
        let end = witness(
            pair,
            checks
                .iter()
                .find(|c| c["id"] == "initiator_head_4s")
                .unwrap(),
        );
        // Review positions use tenths of a millimeter. Compare against the
        // returned stance because the first weighted sample has already moved.
        for (id, bone) in [("initiator_L_foot", 13usize), ("initiator_R_foot", 16)] {
            let check = checks.iter().find(|c| c["id"] == id).unwrap();
            assert_eq!(check["passed"], false);
            assert!(
                (check["measured"].as_f64().unwrap() - 100.0).abs() < 2.0,
                "{check}"
            );
            let peak = witness(pair, check);
            assert!((peak["clip"].as_f64().unwrap() - 2.0).abs() < 0.001);
            let xy = |frame: &Value, axis: usize| {
                frame["actors"][actor]["p"][bone][axis].as_f64().unwrap()
            };
            let dx = xy(peak, 0) - xy(end, 0);
            let dy = xy(peak, 1) - xy(end, 1);
            assert!((dx.hypot(dy) - 1000.0).abs() < 3.0);
        }
    }
}

#[test]
fn paired_reach_corrects_contact_without_changing_independent_checks() {
    let root = starter();
    let pack = root.0.join("hello");
    let exercise = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/dev/paired-reach");
    for role in ["initiator", "target"] {
        let clip = pack.join(format!("clips/turn_and_nod_{role}.bclip"));
        run(
            cli()
                .arg("key-clip")
                .arg(&clip)
                .arg("--keys")
                .arg(exercise.join(format!("keys/{role}.toml")))
                .arg("--out")
                .arg(&clip),
            None,
        );
    }
    let checks = exercise.join("expectations.toml");
    let metrics = |name: &str, stage1: bool, error| {
        let path = root.0.join(format!("{name}.json"));
        let mut cmd = cli();
        cmd.arg("audit")
            .arg(&pack)
            .arg("--expect")
            .arg(&checks)
            .args([
                "--matrix",
                "full",
                "--fps",
                "60",
                "--metrics-only",
                "--out-report",
            ])
            .arg(&path);
        if stage1 {
            cmd.arg("--stage1-ik");
        }
        run(&mut cmd, error);
        let report: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(report["stage1_ik_layer"], stage1);
        assert_eq!(report["scenes"][0]["pairs"].as_array().unwrap().len(), 25);
        report
    };
    let baseline = metrics("before", false, Some("E1009"));
    assert!(baseline["scenes"][0]["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["motion_checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "palm_markers" && c["passed"] == false)));
    drop(baseline);

    let manifest = pack.join("manifest.toml");
    let stock = fs::read_to_string(&manifest).unwrap();
    let fragment = fs::read_to_string(exercise.join("paired-hands.toml")).unwrap();
    fs::write(manifest, format!("{stock}\n{fragment}")).unwrap();
    for (name, stage1) in [("default", false), ("stage1", true)] {
        let report = metrics(name, stage1, None);
        assert_eq!(report["passed_pairs"], 25);
        for pair in report["scenes"][0]["pairs"].as_array().unwrap() {
            assert_eq!(pair["passed"], true);
            let entries = pair["motion_checks"].as_array().unwrap();
            assert_eq!(entries.len(), 11);
            assert!(entries.iter().all(|c| c["passed"] == true), "{entries:?}");
            let check = |id: &str| entries.iter().find(|c| c["id"] == id).unwrap();
            let palm = check("palm_markers");
            assert_eq!(palm["sample_count"], 49);
            assert!(palm["measured"].as_f64().unwrap() <= 20.);
            assert!((1.59999..=2.40001).contains(&palm["at_sec"].as_f64().unwrap()));
            for role in ["initiator", "target"] {
                let end = check(&format!("{role}_head_4s"));
                assert_eq!(end["at_sec"].as_f64(), Some(4.));
                assert!(end["measured"].as_f64().unwrap() <= 1.);
                for side in ["L", "R"] {
                    let foot = check(&format!("{role}_{side}_foot"));
                    assert_eq!(foot["sample_count"], 240);
                    assert!(foot["measured"].as_f64().unwrap() <= 5.);
                }
            }
        }
    }

    // Only the observer moves. A solver that reads the expectations could hide this error.
    let shifted = root.0.join("shifted.toml");
    let source = fs::read_to_string(checks).unwrap();
    let altered = source.replacen(
        "offset_m = [-0.12, 0.0, 0.0]",
        "offset_m = [-0.12, 0.0, 0.08]",
        1,
    );
    assert_ne!(source, altered);
    fs::write(&shifted, altered).unwrap();
    run(
        cli()
            .arg("audit")
            .arg(pack)
            .arg("--expect")
            .arg(shifted)
            .args(["--matrix", "fast", "--fps", "60"]),
        Some("E1009"),
    );
}
