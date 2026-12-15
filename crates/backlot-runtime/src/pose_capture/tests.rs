use super::*;
use crate::{dispatch_ipc_line, LiveIpcState, RuntimeHost};
use backlot_bridge::{
    AnimDictStatus, BridgeCapabilities, EntityHandle, MockBridge, SkeletonMetrics, StampedCommand,
    StudioIpcRequest, SurfaceHit, TransformPod, MAX_IPC_LINE_BYTES,
};
use std::{collections::BTreeMap, sync::Mutex};

pub(crate) fn plan() -> PoseCapturePlan {
    PoseCapturePlan {
        session_id: "offline-a".into(),
        scenario: "backlot.poc.tonic-care:tonic_care_feed".into(),
        scene_id: 1,
        node_id: "tonic_feed_loop".into(),
        contact_index: 0,
        source_socket: "tonic_vial_tip".into(),
        target_socket: "mouth_entry".into(),
        player: EntityHandle::new(1, 1),
        target: EntityHandle::new(2, 1),
        prop_model: "p_bottlemedicine01x".into(),
        calibration_source: "synthetic capsule".into(),
        axis_local_m: [[0.0; 3], [0.125, 0.0, 0.0]],
        radius_m: 0.02,
        coverage_source: "two surveyed mock blocks".into(),
        expected_boxes: 2,
        objects: vec![
            FixedObject {
                raw: 8,
                model_hash: 88,
            },
            FixedObject {
                raw: 9,
                model_hash: 99,
            },
        ],
        max_ticks: 1024,
    }
}

struct Fixture {
    inner: MockBridge,
    tick: u64,
    observed: bool,
    missing: Option<u32>,
    stale: Option<u32>,
    moved: bool,
    attachment_seq: u64,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            inner: MockBridge::default(),
            tick: 0,
            observed: true,
            missing: None,
            stale: None,
            moved: false,
            attachment_seq: 7,
        }
    }
}

impl GameBridge for Fixture {
    fn capabilities(&self) -> BridgeCapabilities {
        self.inner.capabilities()
    }
    fn register_tpose_clip(&mut self, clip_hash: u64) {
        self.inner.register_tpose_clip(clip_hash);
    }
    fn capture_snapshot(&mut self, tick: TickId, world: &mut WorldSnapshot) {
        self.inner.capture_snapshot(tick, world);
    }
    fn execute_commands(&mut self, tick: TickId, cmds: &[StampedCommand]) -> u32 {
        self.tick = tick;
        self.inner.execute_commands(tick, cmds)
    }
    fn anim_dict_status(&self, _: u64) -> AnimDictStatus {
        AnimDictStatus::Loaded
    }
    fn raycast_surface(
        &self,
        o: [f32; 3],
        d: [f32; 3],
        dist: f32,
        ignore: &[EntityHandle],
    ) -> Option<SurfaceHit> {
        self.inner.raycast_surface(o, d, dist, ignore)
    }
    fn observe_capture_pose(&self, q: &PoseQuery) -> Option<ObservedPose> {
        self.observed.then_some(ObservedPose {
            query: PoseQuery {
                tick: self.tick,
                ..*q
            },
            prop_raw: 3,
            attachment_seq: self.attachment_seq,
            socket_bone: backlot_bridge::PH_R_HAND,
            world_from_prop: TransformPod {
                position: [2.0, 3.0, 4.0],
                rotation: [0.0, 0.0, 1.0, 0.0],
            },
            socket_world_m: [2.0, 3.0, 4.1],
            target_world_m: [1.8, 3.0, 4.0],
        })
    }
    fn observe_capture_rig(&self, q: &PoseQuery, out: &mut RigBindings) -> Option<RigSample> {
        out.player_signature = 33;
        out.target_signature = 44;
        out.target.push("FB_LowerLip_000")?;
        out.target.push("FB_UpperLip_000")?;
        Some(RigSample {
            tick: q.tick,
            lip_upper_world_m: [1.875, 3., 4.01],
            lip_lower_world_m: [1.875, 3., 3.99],
            active_finger_mask: 1023,
            facial_max_scale_deviation: 0.,
            terrain_clearance_error_mm: 2.5,
            observed_elbow_twist_deg: 12.,
        })
    }
    fn observe_fixed_box(&self, raw: u32) -> Option<ObservedBox> {
        (self.missing != Some(raw)).then_some(ObservedBox {
            tick: if self.stale == Some(raw) {
                self.tick - 1
            } else {
                self.tick
            },
            raw,
            model_hash: raw * 11,
            center_world: [raw as f32, f32::from(self.moved), 1.0],
            half_extents: [0.5; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
        })
    }
}

pub(crate) fn request(
    state: &Arc<Mutex<LiveIpcState>>,
    req: StudioIpcRequest,
) -> StudioIpcResponse {
    let reply = dispatch_ipc_line(&serde_json::to_string(&req).unwrap(), state);
    assert!(reply.ends_with('\n') && reply.len() <= MAX_IPC_LINE_BYTES);
    serde_json::from_str(&reply).unwrap()
}

#[test]
fn real_tonic_scene_joins_only_observed_pose_and_same_tick_boxes() {
    real_tonic_scene(0.0);
}

/// Sub-micron target offsets stand in for platform libm differences. Each
/// once flipped the wrist rescue at tick 218 on Linux, as CI saw on Windows.
#[test]
fn real_tonic_scene_reach_is_stable_under_sub_micron_offsets() {
    for nudge_m in [2e-7, 1e-6, -1e-6] {
        real_tonic_scene(nudge_m);
    }
}

fn real_tonic_scene(nudge_m: f32) {
    let mut f = Fixture::default();
    let mut p = plan();
    let skel = SkeletonMetrics::preset_average();
    p.player = f.inner.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    p.target = f.inner.spawn_actor(
        2,
        TransformPod {
            position: [0.0, -0.8 + nudge_m, 0.0],
            rotation: [0.0, 0.0, 1.0, 0.0],
        },
        skel,
        false,
    );
    let pack = backlot_stage::parse_manifest_toml(include_str!(
        "../../../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care/manifest.toml"
    ))
    .unwrap();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
    let dirs = BTreeMap::from([(pack.pack.id.clone(), dir)]);
    let mut host = RuntimeHost::new(f, &[]);
    host.apply_loaded_packs_with_dirs(&[pack], &dirs, 0).unwrap();
    assert_eq!(host.bclip_library.len(), 2);
    let roles = BTreeMap::from([("initiator".into(), p.player), ("target".into(), p.target)]);
    p.scene_id = host
        .start_scene(hash_canonical_str(&p.scenario), roles, None)
        .unwrap();
    let mut scratch = CaptureScratch::default();
    let mut tick = 0;
    loop {
        tick += 1;
        assert!(tick < 240, "tonic attachment was never active");
        assert!(host.guarded_tick(tick));
        // Make the first Cast meter snapshot available at tick 2 on every test run.
        // Otherwise worker scheduling changes the breathing phase during the reach.
        if tick == 1 {
            host.flush_cast_worker();
        }
        if resolve_query(&p, tick, &host.runner, &host.main_snapshot).is_ok() {
            break;
        }
    }
    // Attachment precedes arm engagement. The initial inactive solve must
    // remain unknown. Exercise the authored loop, including the contact phase.
    let attached = scratch.observe(&p, tick, &host, true);
    assert!(attached.pose.is_some());
    assert!(attached.arm.is_none());
    let mut solved_ticks = 0;
    let mut contact_ticks = 0;
    for _ in 0..240 {
        tick += 1;
        assert!(host.guarded_tick(tick));
        let sample = scratch.observe(&p, tick, &host, true);
        assert_eq!(sample.failure, None);
        if let Some(arm) = sample.arm {
            assert_eq!(arm.tick, tick);
            assert!(arm.elbow_twist_deg.is_finite());
            assert!(!arm.wrist_clamped, "stock reach clamped at tick {tick}");
            solved_ticks += 1;
        }
        if sample.solver_contact.unwrap().entry_contact {
            assert!(sample.arm.is_some());
            contact_ticks += 1;
        }
    }
    assert!(solved_ticks >= 13 && contact_ticks >= 11);
    let mut slot = None;
    CaptureWindow::start(&mut slot, p.clone(), tick - 1);
    let window = slot.as_mut().unwrap();
    let active = window.plan_for_tick(tick).unwrap();
    let first = scratch.observe(&p, tick, &host, true);
    assert_eq!(first.failure, None);
    assert_eq!(
        first.axis_world_m.unwrap(),
        [[2.0, 3.0, 4.0], [1.875, 3.0, 4.0]]
    );
    assert_eq!(first.obstacle_scan_tick, Some(tick));
    assert_eq!(first.pose.unwrap().query.tick, tick);
    assert_eq!(first.rig.unwrap().tick, tick);
    assert_eq!(first.rig.unwrap().observed_elbow_twist_deg, 12.);
    let mut bad = first.pose.unwrap();
    for rotation in [[0.0; 4], [0.0, 0.0, 0.0, 2.0], [f32::NAN; 4]] {
        bad.world_from_prop.rotation = rotation;
        assert_eq!(p.world_axis(&bad), None);
    }
    let mut overlapping = p.clone();
    overlapping.objects[0].raw = first.pose.unwrap().prop_raw;
    assert_eq!(p.world_axis(&first.pose.unwrap()), first.axis_world_m);
    assert_eq!(overlapping.world_axis(&first.pose.unwrap()), None);
    window.publish(
        tick,
        &active,
        first,
        &scratch.boxes,
        Some(&scratch.bindings),
    );
    assert!(window.history[0].coverage_complete);
    assert_eq!(window.history[0].solver_contact.unwrap().tick, tick);

    let mut wrong = p.clone();
    wrong.target.gen += 1;
    assert_eq!(
        scratch.observe(&wrong, tick, &host, true).failure,
        Some(CaptureFailure::ActorMismatch)
    );
    wrong = p.clone();
    wrong.contact_index += 1;
    assert_eq!(
        scratch.observe(&wrong, tick, &host, true).failure,
        Some(CaptureFailure::ContactMismatch)
    );
    wrong = p.clone();
    wrong.scenario.push_str("_other");
    assert_eq!(
        scratch.observe(&wrong, tick, &host, true).failure,
        Some(CaptureFailure::SceneMismatch)
    );

    use CaptureFailure::*;
    for failure in [
        PoseUnavailable,
        Stale,
        BoxUnavailable,
        BoxMoved,
        RigChanged,
        AttachmentChanged,
    ] {
        tick += 1;
        assert!(host.guarded_tick(tick));
        host.bridge.observed = failure != PoseUnavailable;
        host.bridge.stale = (failure == Stale).then_some(9);
        host.bridge.missing = (failure == BoxUnavailable).then_some(9);
        host.bridge.moved = failure == BoxMoved;
        if failure == AttachmentChanged {
            host.bridge.attachment_seq += 1;
        }
        let attempt = scratch.observe(&p, tick, &host, true);
        if failure == RigChanged {
            scratch.bindings.target_signature += 1;
        }
        window.publish(
            tick,
            &active,
            attempt,
            &scratch.boxes,
            Some(&scratch.bindings),
        );
        assert_eq!(window.history.back().unwrap().failure, Some(failure));
        assert!(!window.history.back().unwrap().coverage_complete);
    }
    assert_eq!((window.seq, window.failed, window.stale), (7, 6, 1));
    assert_eq!(window.boxes.len(), 2);
    assert!(window.history[1].pose.is_none());
    assert!(window.history[2].obstacle_scan_tick.is_none());
    let mut stale_after_reattach = scratch.observe(&p, tick, &host, true);
    stale_after_reattach.failure = Some(Stale);
    window.publish(tick + 1, &active, stale_after_reattach, &[], None);
    assert_eq!(window.stale, 2);
    window.publish(tick + 1, &active, first, &[], None);
    assert_eq!(window.stopped, Some(CaptureStop::Rollback));
    assert_eq!(window.seq, 8);
    assert!(host.abort_scene(p.scene_id));
    assert_eq!(
        scratch.observe(&p, tick, &host, true).failure,
        Some(SceneMismatch)
    );
}

#[test]
fn capture_rejects_incomplete_inventories_and_invalid_calibration() {
    let p = plan();
    for bad in [
        PoseCapturePlan {
            expected_boxes: 3,
            ..p.clone()
        },
        PoseCapturePlan {
            objects: vec![p.objects[0]; 2],
            ..p.clone()
        },
        PoseCapturePlan {
            coverage_source: " ".into(),
            ..p.clone()
        },
        PoseCapturePlan {
            axis_local_m: [[0.0; 3]; 2],
            ..p.clone()
        },
        PoseCapturePlan {
            radius_m: f32::NAN,
            ..p.clone()
        },
        PoseCapturePlan {
            target: p.player,
            ..p.clone()
        },
        PoseCapturePlan {
            max_ticks: 0,
            ..p.clone()
        },
    ] {
        assert!(bad.validate().is_err());
    }
}

#[test]
fn mid_tick_start_waits_for_plan_snapshot_and_keeps_first_failed_attempt() {
    let mut slot = None;
    let mut p = plan();
    p.max_ticks = 1;
    // Tick 11 already took its snapshot without a capture. IPC starts one
    // before the fiber reaches the publication lock.
    CaptureWindow::start(&mut slot, p, 10);
    let w = slot.as_mut().unwrap();
    w.missed_through(11);
    assert_eq!((w.seq, w.gaps, w.dropped, w.stopped), (0, 0, 0, None));

    let active = w.plan_for_tick(12).unwrap();
    let host = RuntimeHost::new(Fixture::default(), &[]);
    let sample = CaptureScratch::default().observe(&active, 12, &host, false);
    w.publish(12, &active, sample, &[], None);
    assert_eq!((w.seq, w.gaps, w.dropped, w.failed), (1, 0, 0, 1));
    assert_eq!(w.stopped, Some(CaptureStop::Limit));
    let first = &w.history[0];
    assert_eq!((first.trace_seq, first.tick), (1, 12));
    assert_eq!(first.failure, Some(CaptureFailure::TickFailed));
}

#[test]
fn bounded_ipc_pages_preserve_failed_attempts_gaps_and_window_identity() {
    let state = Arc::new(Mutex::new(LiveIpcState::default()));
    let start = StudioIpcRequest::StartPoseCapture {
        plan: Box::new(plan()),
    };
    assert!(matches!(
        request(&state, start.clone()),
        StudioIpcResponse::Error { .. }
    ));
    {
        let mut s = state.lock().unwrap();
        s.status.attached = true;
        s.status.single_player_safe = true;
    }
    assert_eq!(
        request(&state, start.clone()),
        StudioIpcResponse::PoseCaptureStarted { capture_id: 1 }
    );
    assert!(matches!(
        request(&state, start.clone()),
        StudioIpcResponse::Error { .. }
    ));
    let mut sample = PoseAttempt {
        arm: None,
        rig: None,
        faults: None,
        trace_seq: 0,
        tick: 0,
        solver_contact: None,
        coverage_complete: false,
        pose: None,
        obstacle_scan_tick: None,
        axis_world_m: None,
        failure: Some(CaptureFailure::PoseUnavailable),
    };
    let old_plan = {
        let mut s = state.lock().unwrap();
        let w = s.pose_capture.as_mut().unwrap();
        let p = w.plan_for_tick(1).unwrap();
        let cap = w.history.capacity();
        for tick in 2..=HISTORY as u64 + 2 {
            sample.tick = tick;
            w.publish(tick, &p, sample, &[], None);
        }
        assert_eq!(w.history.capacity(), cap);
        p
    };
    let mut after_seq = 0;
    let mut seen = 0;
    loop {
        let StudioIpcResponse::PoseCapturePage(page) = request(
            &state,
            StudioIpcRequest::ReadPoseCapture {
                capture_id: 1,
                after_seq,
            },
        ) else {
            panic!()
        };
        assert_eq!((page.oldest_seq, page.dropped, page.gaps), (3, 2, 1));
        assert_eq!(page.next_cursor, page.attempts.last().unwrap().trace_seq);
        for a in &page.attempts {
            assert_eq!((a.trace_seq, a.tick), (seen + 3, seen + 3));
            assert!(a.failure.is_some());
            seen += 1;
        }
        after_seq = page.next_cursor;
        if after_seq == page.latest_seq {
            break;
        }
    }
    assert_eq!(seen, HISTORY as u64);
    let StudioIpcResponse::PoseCapturePage(page) =
        request(&state, StudioIpcRequest::StopPoseCapture { capture_id: 1 })
    else {
        panic!()
    };
    assert_eq!(page.stopped, Some(CaptureStop::Requested));
    assert_eq!(
        request(&state, start),
        StudioIpcResponse::PoseCaptureStarted { capture_id: 2 }
    );
    assert!(matches!(
        request(
            &state,
            StudioIpcRequest::ReadPoseCapture {
                capture_id: 1,
                after_seq: 0
            }
        ),
        StudioIpcResponse::Error { .. }
    ));
    let mut s = state.lock().unwrap();
    let w = s.pose_capture.as_mut().unwrap();
    w.publish(1, &old_plan, sample, &[], None);
    w.missed_through(1);
    assert_eq!((w.seq, w.gaps, w.history.len()), (0, 0, 0));
    let p = w.plan_for_tick(2).unwrap();
    w.stop(CaptureStop::Safety);
    w.publish(2, &p, sample, &[], None);
    assert_eq!((w.seq, w.gaps, w.history.len()), (0, 0, 0));
}

#[test]
fn full_inventory_round_trips_with_measured_poses_and_frozen_box_ticks() {
    let state = Arc::new(Mutex::new(LiveIpcState::default()));
    let mut p = plan();
    p.objects = (10..10 + MAX_FIXED_BOXES as u32)
        .map(|raw| FixedObject {
            raw,
            model_hash: raw * 11,
        })
        .collect();
    p.expected_boxes = MAX_FIXED_BOXES;
    p.max_ticks = PAGE as u32 + 1;
    p.coverage_source = "\\".repeat(256);
    let mut fixture = Fixture::default();
    let mut scratch = CaptureScratch::default();
    {
        let mut s = state.lock().unwrap();
        CaptureWindow::start(&mut s.pose_capture, p, 0);
        let w = s.pose_capture.as_mut().unwrap();
        let active = w.plan_for_tick(1).unwrap();
        for tick in 1..=u64::from(active.max_ticks) {
            fixture.tick = tick;
            let query = PoseQuery {
                tick,
                scene_id: active.scene_id,
                player: active.player,
                target: active.target,
                prop_hash: hash_canonical_str(&active.prop_model),
                model_hash: joaat(&active.prop_model),
                target_bone: backlot_bridge::bones::SKEL_HEAD,
            };
            let mut sample = PoseAttempt {
                arm: None,
                rig: None,
                faults: None,
                trace_seq: 0,
                tick,
                pose: None,
                obstacle_scan_tick: None,
                axis_world_m: None,
                solver_contact: Some(SolverContact {
                    tick,
                    depth_m: 0.01,
                    radial_offset_m: [0.0; 2],
                    entry_contact: true,
                }),
                coverage_complete: false,
                failure: None,
            };
            scratch
                .measure(&active, query, &fixture, &mut sample)
                .unwrap();
            w.publish(tick, &active, sample, &scratch.boxes, None);
        }
    }
    let mut cursor = 0;
    while cursor <= PAGE as u64 {
        let StudioIpcResponse::PoseCapturePage(page) = request(
            &state,
            StudioIpcRequest::ReadPoseCapture {
                capture_id: 1,
                after_seq: cursor,
            },
        ) else {
            panic!()
        };
        assert_eq!(page.stopped, Some(CaptureStop::Limit));
        assert_eq!(page.boxes.len(), MAX_FIXED_BOXES);
        assert!(page.boxes.iter().all(|b| b.tick == 1));
        assert!(!page.attempts.is_empty());
        for a in &page.attempts {
            cursor += 1;
            assert_eq!((a.tick, a.trace_seq), (cursor, cursor));
            assert_eq!(a.obstacle_scan_tick, Some(cursor));
            assert_eq!(a.pose.unwrap().query.tick, cursor);
            assert!(a.coverage_complete && a.failure.is_none());
        }
        assert_eq!(page.next_cursor, cursor);
    }
    assert_eq!(cursor, PAGE as u64 + 1);
}

#[test]
fn guarded_cancellation_rejects_reused_id_or_changed_plan() {
    let state = Arc::new(Mutex::new(LiveIpcState::default()));
    {
        let mut s = state.lock().unwrap();
        s.status.attached = true;
        s.status.single_player_safe = true;
        s.status.core_generation = 2;
        s.status.core_loaded_unix_ms = 500;
        CaptureWindow::start(&mut s.pose_capture, plan(), 0);
    }
    let stop = |generation, loaded, p| {
        request(
            &state,
            StudioIpcRequest::CancelPoseCapture {
                capture_id: 1,
                plan: Box::new(p),
                core_generation: generation,
                core_loaded_unix_ms: loaded,
            },
        )
    };
    let mut other = plan();
    other.session_id.push('x');
    for response in [
        stop(1, 500, plan()),
        stop(2, 400, plan()),
        stop(2, 500, other),
    ] {
        assert!(matches!(response, StudioIpcResponse::Error { .. }));
    }
    let StudioIpcResponse::PoseCapturePage(page) = stop(2, 500, plan()) else {
        panic!()
    };
    assert_eq!(page.stopped, Some(CaptureStop::Requested));
}

#[test]
fn stop_accounts_for_unpublished_ticks_and_advances_past_trailing_gaps() {
    let state = Arc::new(Mutex::new(LiveIpcState::default()));
    let missed = {
        let mut s = state.lock().unwrap();
        s.status.attached = true;
        s.status.single_player_safe = true;
        s.status.tick = 10;
        Arc::clone(&s.missed_capture_tick)
    };
    for (id, ticks, reason) in [(1, 5, CaptureStop::Requested), (2, 2, CaptureStop::Limit)] {
        let start = StudioIpcRequest::StartPoseCapture {
            plan: Box::new(PoseCapturePlan {
                max_ticks: ticks,
                ..plan()
            }),
        };
        assert_eq!(
            request(&state, start),
            StudioIpcResponse::PoseCaptureStarted { capture_id: id }
        );
        let end = 10 + 2 * id;
        let mut s = state.lock().unwrap();
        let window = s.pose_capture.as_mut().unwrap();
        window.plan_for_tick(end - 1).unwrap();
        drop(s);
        missed.store(end, std::sync::atomic::Ordering::Release);
        let StudioIpcResponse::PoseCapturePage(page) =
            request(&state, StudioIpcRequest::StopPoseCapture { capture_id: id })
        else {
            panic!()
        };
        assert_eq!(page.stopped, Some(reason));
        assert!(page.attempts.is_empty());
        assert_eq!(
            (page.latest_seq, page.next_cursor, page.gaps, page.dropped),
            (2, 2, 2, 2)
        );
    }
}
