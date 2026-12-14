use super::super::evaluate_with_options;
use super::*;
use backlot_bridge::{
    bones::SKEL_HEAD, hash_canonical_str, joaat, EntityHandle, TransformPod, PH_R_HAND,
};
use serde_json::Value;
use std::path::Path;

fn recording() -> Recording {
    let plan = PoseCapturePlan {
        scenario: strict::SCENE.into(),
        scene_id: 6,
        session_id: "offline-test".into(),
        node_id: "tonic_feed_loop".into(),
        contact_index: 0,
        source_socket: "tonic_vial_tip".into(),
        target_socket: "mouth_entry".into(),
        prop_model: "p_bottlemedicine01x".into(),
        player: EntityHandle::new(1, 3),
        target: EntityHandle::new(2, 4),
        calibration_source: "synthetic".into(),
        axis_local_m: [[0., 0., -0.1], [0., 0., 0.1]],
        radius_m: 0.01,
        coverage_source: "two blocks".into(),
        expected_boxes: 2,
        objects: vec![
            FixedObject {
                raw: 4,
                model_hash: 400,
            },
            FixedObject {
                raw: 5,
                model_hash: 500,
            },
        ],
        max_ticks: 13,
    };
    let mut bindings = RigBindings {
        player_signature: 9,
        target_signature: 8,
        has_forearm_roll_helper: true,
        ..Default::default()
    };
    bindings.player.push("FB_Jaw_000").unwrap();
    for name in ["FB_UpperLip_000", "FB_LowerLip_000"] {
        bindings.target.push(name).unwrap();
    }
    let boxes = plan
        .objects
        .iter()
        .map(|ob| ObservedBox {
            tick: 81,
            raw: ob.raw,
            model_hash: ob.model_hash,
            center_world: [if ob.raw == 4 { 2.0 } else { 0.0 }, 0.0, 0.0],
            half_extents: [0.02; 3],
            rotation: TransformPod::IDENTITY.rotation,
        })
        .collect();
    let counters = ProbeCounters {
        native_failures: 42,
        hook_errors: 1,
        caught_seh: 7,
    };
    let attempts: Vec<_> = (1..=13)
        .map(|seq| {
            let tick = 80 + seq;
            let pose = ObservedPose {
                query: PoseQuery {
                    tick,
                    scene_id: plan.scene_id,
                    player: plan.player,
                    target: plan.target,
                    prop_hash: hash_canonical_str(&plan.prop_model),
                    model_hash: joaat(&plan.prop_model),
                    target_bone: SKEL_HEAD,
                },
                prop_raw: 3,
                attachment_seq: 17,
                world_from_prop: TransformPod {
                    position: [0.034, 0., 0.],
                    ..TransformPod::IDENTITY
                },
                socket_bone: PH_R_HAND,
                socket_world_m: [0.047, 0., 0.],
                target_world_m: [0.1, 0., 0.8],
            };
            // Exclude approach and release from contact-only means.
            let z = if seq == 1 || seq == 13 { 0.14 } else { 0.1 };
            PoseAttempt {
                trace_seq: seq,
                tick,
                pose: Some(pose),
                axis_world_m: plan.world_axis(&pose),
                solver_contact: Some(SolverContact {
                    tick,
                    depth_m: 0.02,
                    radial_offset_m: [0.0; 2],
                    entry_contact: true,
                }),
                arm: Some(ArmSolve {
                    diagnostic: None,
                    tick,
                    wrist_clamped: false,
                    elbow_twist_deg: 0.0,
                }),
                rig: Some(RigSample {
                    tick,
                    lip_upper_world_m: [0.04, 0.002, z],
                    lip_lower_world_m: [0.04, -0.002, z],
                    active_finger_mask: if seq == 1 {
                        1
                    } else {
                        ((1 << 10) - 1) | (1u64 << 37)
                    },
                    observed_elbow_twist_deg: if seq == 1 { 12.0 } else { 4.0 },
                    terrain_clearance_error_mm: -7.5,
                    facial_max_scale_deviation: 0.0,
                }),
                faults: Some(ProbeInterval {
                    before: counters,
                    after: counters,
                }),
                obstacle_scan_tick: Some(tick),
                coverage_complete: true,
                failure: None,
            }
        })
        .collect();
    Recording {
        id: 7,
        status: LiveSessionStatus {
            attached: true,
            single_player_safe: true,
            game_build: "rdr2_testbed:rage8".into(),
            tick: 80,
            core_generation: 1,
            ..Default::default()
        },
        attempts,
        page: Some(Box::new(PoseCapturePage {
            capture_id: 7,
            plan: plan.clone(),
            phase: CapturePhase::AfterCommands,
            rig_bindings: Some(Box::new(bindings)),
            boxes,
            attempts: vec![],
            next_cursor: 13,
            oldest_seq: 1,
            latest_seq: 13,
            dropped: 0,
            gaps: 0,
            failed: 0,
            stale: 0,
            stopped: Some(CaptureStop::Limit),
        })),
        plan,
    }
}

fn check(r: &Recording, expected: bool) -> Value {
    let value = report::build(r, "1491.50", None);
    let encoded = serde_json::to_vec(&value).unwrap();
    let decoded = serde_json::from_slice(&encoded).unwrap();
    let result = evaluate_with_options(
        &decoded,
        &QaOptions {
            path: Path::new("test.json"),
            scenario: true,
            strict: true,
        },
    );
    assert_eq!(result.ok, expected, "{:?}", result.diagnostics);
    decoded
}

#[test]
fn derives_contact_from_lips_and_geometry_not_head_or_solver_predictions() {
    let result = check(&recording(), true);
    let m = &result["metrics"];
    assert_eq!(m["contact_sample_count"], 11);
    assert_eq!(m["active_curled_fingers"], 11);
    assert_eq!(m["max_elbow_twist_deg"], 12.0);
    assert_eq!(m["max_terrain_clearance_error_mm"], 7.5);
    assert!((m["prop_tip_to_mouth_mean_mm"].as_f64().unwrap() - 6.0).abs() < 0.001);
    assert!((m["prop_grip_to_ph_hand_error_mm"].as_f64().unwrap() - 3.0).abs() < 0.001);
    assert!(
        (result["probe_samples"][0]["obstacle_clearance_mm"]
            .as_f64()
            .unwrap()
            - 4.0)
            .abs()
            < 0.001
    );
    assert_eq!(result["native_trace"]["end_seq"], 13);
    assert_eq!(result["native_trace"]["entries"][0]["fault"], false);
    assert_eq!(m["seh_fault_count"], 0);
}

#[test]
fn injected_overlap_and_between_tick_crossing_fail_replay() {
    let mut r = recording();
    r.page.as_mut().unwrap().boxes[1].center_world[0] = 0.01;
    let value = check(&r, false);
    assert_eq!(value["metrics"]["obstacle_clip_count"], 13);
    let mut r = recording();
    let a = &mut r.attempts[6];
    let pose = a.pose.as_mut().unwrap();
    pose.world_from_prop.position[0] *= -1.;
    pose.socket_world_m[0] *= -1.;
    a.axis_world_m = r.plan.world_axis(pose);
    let rig = a.rig.as_mut().unwrap();
    rig.lip_upper_world_m[0] *= -1.;
    rig.lip_lower_world_m[0] *= -1.;
    let value = check(&r, false);
    assert_eq!(value["metrics"]["obstacle_clip_count"], 0);
    assert!(strict::validate(&value).unwrap_err().contains("sweep"));
}

#[test]
fn rejects_drops_failed_stale_duplicate_unrelated_and_truncated_evidence() {
    let cases: &[fn(&mut Recording)] = &[
        |r| {
            r.attempts.remove(5);
        },
        |r| r.page.as_mut().unwrap().dropped = 1,
        |r| r.page.as_mut().unwrap().stale = 1,
        |r| r.page.as_mut().unwrap().stopped = Some(CaptureStop::Safety),
        |r| r.page.as_mut().unwrap().next_cursor = 11,
        |r| r.page.as_mut().unwrap().boxes[1].model_hash += 1,
        |r| r.page.as_mut().unwrap().rig_bindings = None,
        |r| r.attempts[4].failure = Some(CaptureFailure::BoxUnavailable),
        |r| r.attempts[3] = r.attempts[2],
        |r| r.attempts[3].trace_seq += 1,
        |r| r.attempts[4].rig.as_mut().unwrap().tick -= 1,
        |r| r.attempts[4].pose.as_mut().unwrap().query.scene_id += 1,
        |r| r.attempts[4].pose.as_mut().unwrap().query.target.gen += 1,
        |r| r.attempts[4].pose.as_mut().unwrap().attachment_seq += 1,
        |r| {
            r.attempts[4]
                .pose
                .as_mut()
                .unwrap()
                .world_from_prop
                .position[1] += 1.0
        },
        |r| r.attempts[4].obstacle_scan_tick = None,
        |r| r.attempts[4].rig = None,
        |r| r.attempts[4].arm = None,
        |r| r.attempts[4].faults = None,
    ];
    for mutate in cases {
        let mut r = recording();
        mutate(&mut r);
        let result = check(&r, false);
        assert_eq!(
            result["probe_samples"].as_array().unwrap().len(),
            r.attempts.len()
        );
    }
}

#[test]
fn never_defaults_rig_or_native_faults_to_success() {
    let cases: &[fn(&mut PoseAttempt)] = &[
        |a| a.rig.as_mut().unwrap().active_finger_mask = 0,
        |a| a.rig.as_mut().unwrap().observed_elbow_twist_deg = 36.,
        |a| a.rig.as_mut().unwrap().terrain_clearance_error_mm = 16.,
        |a| a.rig.as_mut().unwrap().facial_max_scale_deviation = 0.01,
        |a| a.arm.as_mut().unwrap().wrist_clamped = true,
        |a| a.faults.as_mut().unwrap().after.hook_errors += 1,
        |a| a.faults.as_mut().unwrap().after.native_failures += 1,
        |a| a.faults.as_mut().unwrap().after.caught_seh += 1,
        |a| a.faults.as_mut().unwrap().before.caught_seh -= 1,
    ];
    for mutate in cases {
        let mut r = recording();
        mutate(&mut r.attempts[11]);
        check(&r, false);
    }
}

fn pages(mut r: Recording) -> (Box<PoseCapturePage>, Box<PoseCapturePage>) {
    let mut first = r.page.take().unwrap();
    let mut last = first.clone();
    last.attempts = r.attempts.split_off(5);
    first.attempts = r.attempts;
    first.stopped = None;
    first.latest_seq = 5;
    first.next_cursor = 5;
    (first, last)
}

#[test]
fn paged_capture_rejects_plan_id_geometry_and_cursor_changes() {
    let mut r = recording();
    let (first, last) = pages(recording());
    r.page = None;
    r.attempts.clear();
    assert!(!r.push(first).unwrap());
    for mutate in [
        (|p: &mut PoseCapturePage| p.plan.session_id.push('x')) as fn(&mut PoseCapturePage),
        |p| p.capture_id += 1,
        |p| p.next_cursor -= 1,
        |p| p.boxes[1].raw += 1,
        |p| p.rig_bindings.as_mut().unwrap().target_signature += 1,
    ] {
        let mut bad = last.clone();
        mutate(&mut bad);
        assert!(r.push(bad).is_err());
    }
    assert!(r.push(last).unwrap());
    check(&r, true);
}

#[test]
fn rejects_contact_only_partial_or_reversed_approaches() {
    for (first, last) in [(true, true), (true, false), (false, true)] {
        let mut r = recording();
        for (replace, idx) in [(first, 0), (last, 12)] {
            if replace {
                let rig = r.attempts[idx].rig.as_mut().unwrap();
                rig.lip_upper_world_m[2] = 0.1;
                rig.lip_lower_world_m[2] = 0.1;
            }
        }
        let v = check(&r, false);
        assert!(v["collection_error"].as_str().unwrap().contains("release"));
    }
    let mut r = recording();
    r.attempts[1].pose.as_mut().unwrap().target_world_m = [0.04, 0., 0.01];
    let v = check(&r, false);
    assert!(v["collection_error"].as_str().unwrap().contains("inward"));
}

#[test]
fn asynchronous_faults_count_even_when_each_sample_interval_is_clean() {
    let mut r = recording();
    for row in &mut r.attempts[4..] {
        let f = row.faults.as_mut().unwrap();
        f.before.caught_seh += 1;
        f.after.caught_seh += 1;
    }
    let v = check(&r, false);
    assert_eq!(v["native_trace"]["entries"][4]["seh_fault"], true);
    assert_eq!(v["native_trace"]["entries"][5]["seh_fault"], false);
    // Bad input must not overflow the sum of disjoint reported intervals.
    for index in [0, 2] {
        let f = r.attempts[index].faults.as_mut().unwrap();
        f.before.caught_seh = 0;
        f.after.caught_seh = u64::MAX;
    }
    r.attempts[1].faults = None;
    check(&r, false);
}

#[test]
fn timeout_stops_only_the_owned_capture_and_preserves_partial_evidence() {
    let mut r = recording();
    let (first, mut last) = pages(recording());
    last.stopped = Some(CaptureStop::Requested);
    r.page = None;
    r.attempts.clear();
    r.push(first.clone()).unwrap();
    assert!(r
        .poll(&mut |_| panic!("deadline passed"), Duration::ZERO)
        .is_err());
    let mut status = r.status.clone();
    status.tick = 93;
    let mut state = 0;
    r.cancel(&mut |req| {
        state += 1;
        Ok(match (state, req) {
            (1 | 5, Request::GetStatus) => Response::Status(status.clone()),
            (
                2,
                Request::ReadPoseCapture {
                    capture_id: 7,
                    after_seq: 5,
                },
            ) => {
                let mut live = first.clone();
                live.attempts.clear();
                Response::PoseCapturePage(live)
            }
            (
                3,
                Request::CancelPoseCapture {
                    capture_id: 7,
                    core_generation: 1,
                    plan,
                    ..
                },
            ) => {
                assert_eq!(*plan, first.plan);
                let mut stopped = first.clone();
                stopped.stopped = Some(CaptureStop::Requested);
                Response::PoseCapturePage(stopped)
            }
            (4, Request::ReadPoseCapture { after_seq: 5, .. }) => {
                Response::PoseCapturePage(last.clone())
            }
            _ => panic!("unexpected IPC call"),
        })
    })
    .unwrap();
    assert_eq!(state, 5);
    assert_eq!(r.attempts.len(), 13);
    check(&r, false);
    r.page = None;
    status.core_generation += 1;
    assert!(r
        .cancel(&mut |req| {
            assert_eq!(req, Request::GetStatus);
            Ok(Response::Status(status.clone()))
        })
        .is_err());
}

#[test]
fn collector_saves_real_wire_pages_replays_output_and_preserves_prior_file() {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let root =
        std::env::temp_dir().join(format!("backlot-collector-{}-{port}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let plan = root.join("plan.json");
    let out = root.join("report.json");
    let r = recording();
    fs::write(&plan, serde_json::to_vec(&r.plan).unwrap()).unwrap();
    let status = r.status.clone();
    let (a, b) = pages(recording());
    let script = [
        (Request::GetStatus, Response::Status(status.clone())),
        (
            Request::StartPoseCapture {
                plan: Box::new(r.plan.clone()),
            },
            Response::PoseCaptureStarted { capture_id: 7 },
        ),
        (
            Request::ReadPoseCapture {
                capture_id: 7,
                after_seq: 0,
            },
            Response::PoseCapturePage(a),
        ),
        (
            Request::ReadPoseCapture {
                capture_id: 7,
                after_seq: 5,
            },
            Response::PoseCapturePage(b),
        ),
        (
            Request::GetStatus,
            Response::Status(LiveSessionStatus { tick: 93, ..status }),
        ),
    ];
    let server = std::thread::spawn(move || {
        for (expected, reply) in script {
            let (mut stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), expected);
            stream
                .write_all(&backlot_bridge::encode_ipc_line(&reply).unwrap())
                .unwrap();
        }
    });
    let args = vec![
        "collect-tonic-care".into(),
        plan.display().to_string(),
        "--game-build".into(),
        "1491.50".into(),
        "--port".into(),
        port.to_string(),
        "--out".into(),
        out.display().to_string(),
        "--format".into(),
        "json".into(),
    ];
    let diag = run(&args).unwrap();
    assert!(diag.ok, "{:?}", diag.diagnostics);
    server.join().unwrap();
    let bytes = fs::read(&out).unwrap();
    let mut opts = Options::try_parse_from(args).unwrap();
    let only_status = |req| {
        assert_eq!(req, Request::GetStatus);
        Ok(Response::Status(r.status.clone()))
    };
    assert!(collect(&opts, only_status).is_err());
    assert_eq!(fs::read(&out).unwrap(), bytes);
    opts.out = root.join("missing").join("report.json");
    assert!(collect(&opts, only_status).is_err());
    opts.out = root.join("refused.json");
    assert_eq!(
        collect(&opts, |req| match req {
            Request::StartPoseCapture { .. } => Err("busy".into()),
            _ => only_status(req),
        })
        .unwrap_err(),
        "busy"
    );
    let failure: Value = serde_json::from_slice(&fs::read(&opts.out).unwrap()).unwrap();
    assert_eq!(failure["collection_error"], "busy");
    assert!(strict::validate(&failure).is_err());
    fs::remove_file(opts.out).unwrap();
    fs::remove_file(plan).unwrap();
    fs::remove_file(out).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
fn incomplete_window_still_reports_independent_geometry_failures() {
    let mut root = check(&recording(), true);
    root["collection_error"] = serde_json::json!("incomplete approach");
    let options = QaOptions { path: Path::new("test.json"), scenario: true, strict: true };
    let result = evaluate_with_options(&root, &options);
    assert!(!result.ok);
    assert_eq!(result.diagnostics[1].code, "I1214");
    root["probe_samples"].as_array_mut().unwrap().remove(2);
    let result = evaluate_with_options(&root, &options);
    assert!(!result.ok);
    assert_eq!(result.diagnostics[0].code, "E1212");
    assert_eq!(result.diagnostics[1].code, "E1214");
    assert!(result.diagnostics[1].message.contains("consecutive"));
}

#[test]
fn batches_live_reads_and_drains_stopped_pages_without_delay() {
    let mut r = recording();
    let budget = Duration::from_secs(30);
    r.plan.max_ticks = 512;
    let page = r.page.as_mut().unwrap();
    page.stopped = None;
    assert_eq!(r.read_delay(budget), Duration::from_secs(1));
    assert_eq!(
        r.read_delay(Duration::from_millis(8)),
        Duration::from_millis(4)
    );
    r.page.as_mut().unwrap().latest_seq = 510;
    assert_eq!(r.read_delay(budget), Duration::from_millis(32));
    for stop in [
        CaptureStop::Limit,
        CaptureStop::Safety,
        CaptureStop::Requested,
    ] {
        r.page.as_mut().unwrap().stopped = Some(stop);
        assert_eq!(r.read_delay(budget), Duration::ZERO);
    }
    r.page = None;
    assert_eq!(r.read_delay(budget), Duration::ZERO);
}
