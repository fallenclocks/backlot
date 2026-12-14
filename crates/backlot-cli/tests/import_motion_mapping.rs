use std::{fs, process::Command};

use backlot_stage::{import_motion_to_bclip, parse_pose_json_str, MotionImportOptions};
use serde_json::{json, Value};

const ARM: [&str; 4] = [
    "SKEL_R_Clavicle",
    "SKEL_R_UpperArm",
    "SKEL_R_Forearm",
    "SKEL_R_Hand",
];
const UNKNOWN: [&str; 4] = ["segment_a", "segment_b", "segment_c", "segment_d"];

// Root has two children. Walking only the pelvis subtree loses the reaching arm.
fn reach(arm: [&str; 4], moving: bool) -> String {
    let names = [
        "SKEL_ROOT",
        "SKEL_Pelvis",
        "SKEL_Spine0",
        "SKEL_Spine1",
        arm[0],
        arm[1],
        arm[2],
        arm[3],
    ];
    let mut joints = vec![json!({"name": names[0]})];
    for (index, name) in names.iter().enumerate().skip(1) {
        let parent = if index == 2 { 0 } else { index - 1 };
        joints.push(json!({"name":name,"parent":names[parent],"offset":[0.0,0.2,0.0]}));
    }
    let frames: Vec<_> = (0..31)
        .map(|frame| {
            let t = if moving { frame as f32 / 30.0 } else { 0.0 };
            json!({"axis_angle":{(arm[1]):[t,0,0],(arm[2]):[0,0,t*0.5]}})
        })
        .collect();
    json!({"fps":30, "joints":joints, "frames":frames}).to_string()
}

#[test]
fn sibling_spine_reach_recovers_moving_control_and_rejects_broken_chains() {
    let source = parse_pose_json_str(&reach(UNKNOWN, true)).unwrap();
    let mut opts = MotionImportOptions::default();
    let partial = import_motion_to_bclip(&source, &opts).unwrap();
    assert_eq!(partial.report.frame_count, 31);
    assert_eq!(partial.report.fps, 30);
    assert_eq!(partial.report.mapped_bones.len(), 4);
    assert_eq!(partial.report.unmapped_joints, UNKNOWN);
    assert_eq!(partial.report.unmapped_animated_joints, &UNKNOWN[1..3]);
    let control = |arm, moving| {
        import_motion_to_bclip(
            &parse_pose_json_str(&reach(arm, moving)).unwrap(),
            &MotionImportOptions::default(),
        )
        .unwrap()
        .bclip
        .try_to_bytes()
        .unwrap()
    };
    assert_eq!(
        partial.bclip.try_to_bytes().unwrap(),
        control(UNKNOWN, false)
    );
    opts.required_chains.push(ARM.map(String::from).to_vec());
    assert!(import_motion_to_bclip(&source, &opts)
        .unwrap_err()
        .to_string()
        .contains("SKEL_R_Clavicle"));
    opts.joint_map = UNKNOWN
        .into_iter()
        .zip(ARM)
        .map(|(s, d)| (s.into(), d.into()))
        .collect();
    let full = import_motion_to_bclip(&source, &opts).unwrap();
    assert_eq!(full.report.mapped_bones.len(), 8);
    assert!(full.report.unmapped_animated_joints.is_empty());
    assert_eq!(full.bclip.try_to_bytes().unwrap(), control(ARM, true));
    assert_ne!(full.bclip.try_to_bytes().unwrap(), control(ARM, false));
    let mut disconnected = source;
    disconnected.joints[6].parent = Some(1);
    assert!(import_motion_to_bclip(&disconnected, &opts)
        .unwrap_err()
        .to_string()
        .contains("disconnected"));
}

#[test]
fn cli_reports_loss_and_rejects_ambiguous_chain_before_writing() {
    let dir = std::env::temp_dir().join(format!("backlot_reach_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("reach.json");
    let out = dir.join("reach.bclip");
    fs::write(&input, reach(UNKNOWN, true)).unwrap();
    let run = |args: &[&str], success: bool| -> Value {
        let result = Command::new(env!("CARGO_BIN_EXE_backlot-cli"))
            .args(["--format", "json", "import-motion"])
            .arg(&input)
            .arg("--out")
            .arg(&out)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(result.status.success(), success, "{result:?}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["ok"], success);
        report["diagnostics"].clone()
    };
    let diagnostics = run(&[], true);
    let warnings: Vec<_> = diagnostics
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "W0710")
        .collect();
    assert_eq!(warnings.len(), 2);
    assert!(warnings[0]["message"]
        .as_str()
        .unwrap()
        .contains("segment_b"));
    let duplicate = [
        "--map-joint",
        "segment_a=SKEL_R_UpperArm",
        "--map-joint",
        "segment_b=SKEL_R_UpperArm",
    ];
    let warnings = run(&duplicate, true);
    let warning = warnings
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "W0711")
        .unwrap();
    for text in ["SKEL_R_UpperArm", "segment_a", "segment_b", "animated=true"] {
        assert!(warning["message"].as_str().unwrap().contains(text));
    }
    fs::write(&out, b"preserve").unwrap();
    let chain = ["--require-chain", "SKEL_R_UpperArm,SKEL_R_Forearm"];
    run(&chain, false);
    run(&[duplicate.as_slice(), chain.as_slice()].concat(), false);
    assert_eq!(fs::read(&out).unwrap(), b"preserve");
    run(
        &[
            chain.as_slice(),
            &[
                "--map-joint",
                "segment_b=SKEL_R_UpperArm",
                "--map-joint",
                "segment_c=SKEL_R_Forearm",
            ],
        ]
        .concat(),
        true,
    );
    fs::remove_dir_all(&dir).unwrap();
}
