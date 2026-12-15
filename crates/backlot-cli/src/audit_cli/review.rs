//! Self-contained review of sampled world-space FK. Never embed dense collision data.
use super::{find_bone_transform, flag_kind_label};
use backlot_bridge::bones::*;
use backlot_stage::{ActorRigPose, AuditMatrixMode, AuditReport, PackManifest};
use serde::Serialize;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    // Resolve existing symlinks, even when the output itself does not yet exist.
    fn key(p: &Path) -> PathBuf {
        if let Ok(real) = p.canonicalize() {
            return real;
        }
        if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
            if parent != p && !parent.as_os_str().is_empty() {
                return key(parent).join(name);
            }
        }
        std::path::absolute(p).unwrap_or_else(|_| p.to_owned())
    }
    let key_a = key(&std::path::absolute(a).unwrap_or_else(|_| a.to_owned()));
    let key_b = key(&std::path::absolute(b).unwrap_or_else(|_| b.to_owned()));
    key_a == key_b || (cfg!(windows) && key_a.as_os_str().eq_ignore_ascii_case(key_b.as_os_str()))
}

pub(super) fn within_budget(packs: &[PackManifest], mode: AuditMatrixMode) -> bool {
    let paired = backlot_stage::build_matrix_pairs(mode).len();
    let solo = backlot_stage::canonical_audit_builds().len();
    packs
        .iter()
        .flat_map(|p| &p.scenes)
        .map(|s| match s.roles.len() {
            0 | 1 => solo,
            actors => paired * actors,
        })
        .sum::<usize>()
        <= 100
}

// Shared with mannequin() in review.js. 0.1 mm position units and 1e-5 xyzw
// quaternion units keep the offline payload small without rounding to whole mm.
const BONES: [u16; 17] = [
    SKEL_PELVIS,
    SKEL_SPINE1,
    SKEL_SPINE3,
    SKEL_NECK_1,
    SKEL_HEAD,
    SKEL_L_UPPER_ARM,
    SKEL_L_FOREARM,
    SKEL_L_HAND,
    SKEL_R_UPPER_ARM,
    SKEL_R_FOREARM,
    SKEL_R_HAND,
    SKEL_L_THIGH,
    SKEL_L_CALF,
    SKEL_L_FOOT,
    SKEL_R_THIGH,
    SKEL_R_CALF,
    SKEL_R_FOOT,
];

const ROTATIONS: [u16; 5] = [
    SKEL_HEAD,
    SKEL_L_FOOT,
    SKEL_R_FOOT,
    SKEL_L_HAND,
    SKEL_R_HAND,
];

#[derive(Serialize)]
struct Pose {
    p: [[i32; 3]; BONES.len()],
    q: [[i32; 4]; ROTATIONS.len()],
}

fn compact(pose: &ActorRigPose) -> io::Result<Pose> {
    let mut result = Pose {
        p: [[0; 3]; BONES.len()],
        q: [[0; 4]; ROTATIONS.len()],
    };
    for (i, id) in BONES.into_iter().enumerate() {
        let bone = find_bone_transform(&pose.bones, id).ok_or_else(|| {
            io::Error::other(format!("missing world bone {id} for {}", pose.role))
        })?;
        if !bone
            .position
            .iter()
            .all(|v| v.is_finite() && v.abs() < 200_000.0)
            || !bone.rotation.iter().all(|v| v.is_finite())
        {
            return Err(io::Error::other("invalid world transform in review"));
        }
        result.p[i] = bone.position.map(|v| (v * 10_000.0).round() as i32);
        if let Some(slot) = ROTATIONS.iter().position(|&b| b == id) {
            result.q[slot] = bone.rotation.map(|v| (v * 100_000.0).round() as i32);
        }
    }
    Ok(result)
}

#[derive(Serialize)]
struct Frame<'a> {
    tick: u64,
    time: f32,
    clip: Option<f32>,
    node: &'a str,
    actors: Vec<Pose>,
}

#[derive(Serialize)]
struct Pair<'a> {
    a: &'a str,
    b: &'a str,
    passed: bool,
    issues: &'a [String],
    flags: Vec<(u64, &'static str, &'a str)>,
    checks: &'a [backlot_stage::audit::MotionCheck],
    #[serde(skip_serializing_if = "Option::is_none")]
    paired_fit: Option<&'a backlot_stage::audit::PairedFitSummary>,
    roles: Vec<&'a str>,
    frames: Vec<Frame<'a>>,
}

#[derive(Serialize)]
struct Scene<'a> {
    pack: &'a str,
    scene: &'a str,
    pairs: Vec<Pair<'a>>,
}

fn payload(report: &AuditReport, fps: u32) -> io::Result<String> {
    let mut scenes = Vec::new();
    for scene in &report.scenes {
        let mut pairs = Vec::new();
        for pair in &scene.pairs {
            let mut frames = Vec::new();
            for k in &pair.keyframes {
                frames.push(Frame {
                    tick: k.tick,
                    time: k.time_sec,
                    clip: k.clip_time_sec,
                    node: &k.node_id,
                    actors: k.poses.iter().map(compact).collect::<io::Result<_>>()?,
                });
            }
            pairs.push(Pair {
                a: &pair.initiator_build,
                b: &pair.target_build,
                passed: pair.passed,
                issues: &pair.issues,
                flags: pair
                    .flagged_ticks
                    .iter()
                    .map(|f| (f.tick, flag_kind_label(f.kind), f.detail.as_str()))
                    .collect(),
                checks: &pair.motion_checks,
                paired_fit: pair.paired_fit.as_ref(),
                roles: pair
                    .keyframes
                    .first()
                    .into_iter()
                    .flat_map(|k| &k.poses)
                    .map(|p| p.role.as_str())
                    .collect(),
                frames,
            });
        }
        scenes.push(Scene {
            pack: &scene.pack_id,
            scene: &scene.scene_id,
            pairs,
        });
    }
    #[derive(Serialize)]
    struct Data<'a> {
        fps: u32,
        stage1: bool,
        scenes: Vec<Scene<'a>>,
    }
    let json = serde_json::to_string(&Data {
        fps,
        stage1: report.stage1_ik_layer,
        scenes,
    })?;
    // Raw-text script elements can be closed by user-controlled identifiers.
    Ok(json.replace('<', "\\u003c"))
}

pub(super) fn export(path: &Path, report: &AuditReport, fps: u32) -> io::Result<()> {
    let json = payload(report, fps)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    // Replace the directory entry rather than following an existing link to a pack file.
    let tmp = path.with_extension(format!("html.{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        let (start, end) = include_str!("review.html")
            .split_once("<!--DATA-->")
            .unwrap();
        write!(
            file,
            "{start}{json}{end}<script>{}</script></body></html>",
            include_str!("review.js")
        )?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit_cli::{execute_audit, parse_audit_args};

    #[test]
    fn review_options_and_conflicts() {
        let parse = |tail: &[&str]| {
            let mut args = vec!["pack".to_owned()];
            args.extend(tail.iter().map(|s| s.to_string()));
            parse_audit_args(&args)
        };
        assert!(parse(&[]).unwrap().review.is_none());
        assert_eq!(
            parse(&["--review", "a.html"]).unwrap().review,
            Some("a.html".into())
        );
        for args in [
            &["--review"][..],
            &["--review", "--fps"],
            &["--review", "manifest.toml"],
            &["--review", "a.html", "--review", "b.html"],
            &["--review", "a.html", "--out-report", "./a.html"],
            &["--review", "new/a.html", "--render-sheet", "new/a.html"],
            &["--review", "a.html", "--expect", "./a.html"],
            &["--expect", "checks.toml", "--out-report", "./checks.toml"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn review_exports_solved_frames_and_escapes_untrusted_names() {
        let path = std::env::temp_dir().join(format!("backlot-review-{}.html", std::process::id()));
        let args = [
            format!(
                "{}/../../templates/sample-anim-pack",
                env!("CARGO_MANIFEST_DIR")
            ),
            "--review".into(),
            path.display().to_string(),
            "--scene".into(),
            "cqc_wall_pin".into(),
        ];
        let opts = parse_audit_args(&args).unwrap();
        let mut report = execute_audit(&opts).audit_report;
        let html = fs::read_to_string(&path).unwrap();
        fs::remove_file(path).unwrap();
        assert!(html.contains("<canvas"));
        assert!(!html.contains("penetrations\":"));
        let hostile = "</script><b>Warning</b>";
        report.scenes[0].scene_id = hostile.to_owned();
        let raw = payload(&report, 60).unwrap();
        assert!(!raw.contains('<'));
        let data: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let scene = &data["scenes"][0];
        assert_eq!(scene["scene"], hostile);
        let frames = scene["pairs"][0]["frames"].as_array().unwrap();
        assert!(!frames.is_empty() && frames.len() <= 310);
        let k = &report.scenes[0].pairs[0].keyframes[0];
        assert_eq!(frames[0]["tick"], k.tick);
        let actors = frames[0]["actors"].as_array().unwrap();
        assert_eq!(actors.len(), 2);
        let head = find_bone_transform(&k.poses[0].bones, SKEL_HEAD).unwrap();
        assert_eq!(actors[0]["p"].as_array().unwrap().len(), BONES.len());
        assert_eq!(
            actors[0]["p"][4],
            serde_json::json!(head.position.map(|v| (v * 10000.).round() as i32))
        );
        assert_eq!(
            actors[0]["q"][0],
            serde_json::json!(head.rotation.map(|v| (v * 100000.).round() as i32))
        );
        let packs = backlot_stage::load_packs_quarantined(&opts.target)
            .unwrap()
            .loaded
            .packs;
        assert!(within_budget(&packs, AuditMatrixMode::Full));
        assert!(!within_budget(
            &[packs[0].clone(), packs[0].clone()],
            AuditMatrixMode::Full
        ));
    }
}
