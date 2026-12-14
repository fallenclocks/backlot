//! One bounded capture per live session. The IPC thread allocates the history
//! and encodes pages. The fiber observes outside the existing IPC try-locks.
use std::{collections::VecDeque, sync::Arc};

use backlot_bridge::{
    hash_canonical_str, joaat, pose_capture::*, GameBridge, ObstacleKind, ObstacleScanEvidence,
    StudioIpcResponse, TickId, WorldObstacle, WorldPerceptionSnapshot, WorldSnapshot,
};
use backlot_stage::{ScenePhase, SceneRunner};

const HISTORY: usize = 512;
const PAGE: usize = 32;

#[cfg(test)]
pub(crate) mod tests;

#[derive(Debug)]
pub(crate) struct CaptureWindow {
    id: u64,
    plan: Arc<PoseCapturePlan>,
    boxes: Vec<ObservedBox>,
    bindings: Option<RigBindings>,
    attachment: Option<(u32, u64, u16)>,
    history: VecDeque<PoseAttempt>,
    armed: bool,
    last_tick: u64,
    seq: u64,
    dropped: u64,
    gaps: u64,
    failed: u64,
    stale: u64,
    stopped: Option<CaptureStop>,
}

fn error(message: &str) -> StudioIpcResponse {
    StudioIpcResponse::Error {
        message: message.into(),
    }
}

impl CaptureWindow {
    pub(crate) fn start(
        slot: &mut Option<Self>,
        plan: PoseCapturePlan,
        tick: TickId,
    ) -> StudioIpcResponse {
        if let Err(msg) = plan.validate() {
            return error(msg);
        }
        if slot.as_ref().is_some_and(|c| c.stopped.is_none()) {
            return error("stop the running pose capture first");
        }
        let id = slot.as_ref().map_or(1, |c| c.id + 1);
        *slot = Some(Self {
            id,
            plan: Arc::new(plan),
            boxes: Vec::with_capacity(MAX_FIXED_BOXES),
            bindings: None,
            attachment: None,
            history: VecDeque::with_capacity(HISTORY),
            armed: false,
            last_tick: tick,
            seq: 0,
            dropped: 0,
            gaps: 0,
            failed: 0,
            stale: 0,
            stopped: None,
        });
        StudioIpcResponse::PoseCaptureStarted { capture_id: id }
    }

    pub(crate) fn active_plan(&self) -> Option<Arc<PoseCapturePlan>> {
        self.stopped.is_none().then(|| Arc::clone(&self.plan))
    }

    /// Only the pre-command snapshot arms a window. A start between the
    /// two IPC locks cannot observe the current tick's full probe interval.
    /// Arm before sampling so even a lost first publication counts as a gap.
    pub(crate) fn plan_for_tick(&mut self, tick: TickId) -> Option<Arc<PoseCapturePlan>> {
        let plan = self.active_plan()?;
        if !self.armed {
            if tick <= self.last_tick {
                self.stop(CaptureStop::Rollback);
                return None;
            }
            self.last_tick = tick - 1;
            self.armed = true;
        }
        Some(plan)
    }

    pub(crate) fn stop(&mut self, reason: CaptureStop) {
        self.stopped.get_or_insert(reason);
    }

    pub(crate) fn page(
        slot: &mut Option<Self>,
        id: u64,
        after: u64,
        stop: bool,
    ) -> StudioIpcResponse {
        let Some(c) = slot.as_mut().filter(|c| c.id == id) else {
            return error("unknown pose capture id");
        };
        if after > c.seq {
            return error("capture cursor is ahead of the trace");
        }
        if stop {
            c.stop(CaptureStop::Requested);
        }
        let attempts: Vec<_> = c
            .history
            .iter()
            .filter(|a| a.trace_seq > after)
            .take(PAGE)
            .copied()
            .collect();
        StudioIpcResponse::PoseCapturePage(Box::new(PoseCapturePage {
            rig_bindings: c.bindings.clone().map(Box::new),
            capture_id: id,
            plan: (*c.plan).clone(),
            phase: CapturePhase::AfterCommands,
            boxes: c.boxes.clone(),
            next_cursor: attempts.last().map_or(c.seq, |a| a.trace_seq),
            attempts,
            oldest_seq: c.history.front().map_or(c.seq + 1, |a| a.trace_seq),
            latest_seq: c.seq,
            dropped: c.dropped,
            gaps: c.gaps,
            failed: c.failed,
            stale: c.stale,
            stopped: c.stopped,
        }))
    }

    pub(crate) fn missed_through(&mut self, tick: TickId) {
        if !self.armed || self.stopped.is_some() || tick <= self.last_tick {
            return;
        }
        let remaining = u64::from(self.plan.max_ticks) - self.seq;
        let missing = (tick - self.last_tick).min(remaining);
        self.gaps += missing;
        self.dropped += missing;
        self.seq += missing;
        self.last_tick = tick;
        if missing == remaining {
            self.stop(CaptureStop::Limit);
        }
    }

    /// Only commit a sample to the exact window that requested it. A busy IPC
    /// lock can skip a publication. Reserve its sequence number and count it.
    pub(crate) fn publish(
        &mut self,
        tick: TickId,
        plan: &Arc<PoseCapturePlan>,
        mut attempt: PoseAttempt,
        boxes: &[ObservedBox],
        bindings: Option<&RigBindings>,
    ) {
        if !self.armed || self.stopped.is_some() || !Arc::ptr_eq(plan, &self.plan) {
            return;
        }
        if tick <= self.last_tick {
            self.stop(CaptureStop::Rollback);
            return;
        }
        self.missed_through(tick - 1);
        if self.stopped.is_some() {
            return;
        }
        self.last_tick = tick;
        self.seq += 1;
        attempt.trace_seq = self.seq;
        if let Some(rig) = attempt.rig {
            if rig.tick != tick {
                attempt.failure = Some(CaptureFailure::Stale);
            } else if let Some(current) = bindings {
                if self.bindings.get_or_insert_with(|| current.clone()) != current {
                    attempt.failure.get_or_insert(CaptureFailure::RigChanged);
                }
            } else {
                attempt.failure.get_or_insert(CaptureFailure::RigChanged);
            }
        }
        if let Some(p) = attempt.pose {
            let identity = (p.prop_raw, p.attachment_seq, p.socket_bone);
            if *self.attachment.get_or_insert(identity) != identity {
                attempt
                    .failure
                    .get_or_insert(CaptureFailure::AttachmentChanged);
            }
        }
        if attempt.failure.is_none()
            && (attempt.pose.is_none()
                || attempt.axis_world_m.is_none()
                || attempt.solver_contact.map(|s| s.tick) != Some(tick)
                || attempt.tick != tick
                || attempt.obstacle_scan_tick != Some(tick)
                || boxes.len() != plan.expected_boxes)
        {
            attempt.failure = Some(CaptureFailure::IncompleteCoverage);
        }
        if attempt.failure.is_none() {
            if self.boxes.is_empty() {
                self.boxes.extend_from_slice(boxes);
            } else if self.boxes.len() != boxes.len()
                || !self.boxes.iter().zip(boxes).all(|(a, b)| {
                    a.raw == b.raw
                        && a.model_hash == b.model_hash
                        && a.center_world == b.center_world
                        && a.half_extents == b.half_extents
                        && a.rotation == b.rotation
                })
            {
                attempt.failure = Some(CaptureFailure::BoxMoved);
            }
        }
        attempt.coverage_complete = attempt.failure.is_none();
        if let Some(reason) = attempt.failure {
            self.failed += 1;
            self.stale += u64::from(reason == CaptureFailure::Stale);
        }
        if self.history.len() == HISTORY {
            self.history.pop_front();
            self.dropped += 1;
        }
        self.history.push_back(attempt);
        if self.seq == u64::from(plan.max_ticks) {
            self.stop(CaptureStop::Limit);
        }
    }
}

#[derive(Debug)]
pub(crate) struct CaptureScratch {
    perception: WorldPerceptionSnapshot,
    pub(crate) bindings: RigBindings,
    pub(crate) boxes: Vec<ObservedBox>,
}

impl Default for CaptureScratch {
    fn default() -> Self {
        Self {
            perception: WorldPerceptionSnapshot::with_capacity(0, MAX_FIXED_BOXES, 0),
            bindings: RigBindings::default(),
            boxes: Vec::with_capacity(MAX_FIXED_BOXES),
        }
    }
}

/// Resolve the active semantic contact using its own pinned manifest and roles.
/// IDs from the request are expectations, never a substitute for the live cast.
fn resolve_query(
    plan: &PoseCapturePlan,
    tick: TickId,
    runner: &SceneRunner,
    world: &WorldSnapshot,
) -> Result<(PoseQuery, SolverContact), CaptureFailure> {
    use CaptureFailure::*;
    if world.tick != tick {
        return Err(Stale);
    }
    let scene = runner.active_scene(plan.scene_id).ok_or(SceneMismatch)?;
    let manifest = &scene.snapshot;
    if scene.phase != ScenePhase::Playing
        || scene.current_node_id != plan.node_id
        || manifest.scene_full_ids.get(&scene.scene_hash) != Some(&plan.scenario)
    {
        return Err(SceneMismatch);
    }
    let spec = manifest
        .scenes
        .get(&scene.scene_hash)
        .ok_or(SceneMismatch)?;
    let node = spec
        .nodes
        .iter()
        .find(|n| n.id == plan.node_id)
        .ok_or(ContactMismatch)?;
    let contact = node
        .contacts
        .get(plan.contact_index)
        .ok_or(ContactMismatch)?;
    if contact.kind != backlot_stage::SemanticContactKind::CorridorAlign
        || contact.source_socket != plan.source_socket
        || contact.target_socket != plan.target_socket
    {
        return Err(ContactMismatch);
    }
    if world.player_handle != plan.player
        || scene.role_bindings.get(&contact.source_role) != Some(&plan.player)
        || scene.role_bindings.get(&contact.target_role) != Some(&plan.target)
        || ![plan.player, plan.target]
            .iter()
            .all(|h| world.actors.iter().any(|a| a.handle == *h))
    {
        return Err(ActorMismatch);
    }
    let anchor_index = usize::from(node.contact_anchor.is_some())
        + node.contact_anchors.len()
        + plan.contact_index;
    let solved = runner
        .solved_prop_contact(plan.scene_id, anchor_index, &plan.target_socket)
        .ok_or(ContactMismatch)?;
    if solved.sample.tick != tick {
        return Err(Stale);
    }
    if !solved.sample.depth_m.is_finite()
        || !solved.sample.radial_offset_m.iter().all(|v| v.is_finite())
    {
        return Err(ContactMismatch);
    }
    let prop_hash = hash_canonical_str(&plan.prop_model);
    if solved.source != plan.player
        || solved.target != plan.target
        || solved.prop_hash != prop_hash
        || !scene.attached_props.contains(&(plan.player, prop_hash))
    {
        return Err(ContactMismatch);
    }
    Ok((
        PoseQuery {
            tick,
            scene_id: scene.instance_id,
            player: plan.player,
            target: plan.target,
            prop_hash,
            model_hash: joaat(&plan.prop_model),
            target_bone: solved.target_bone,
        },
        solved.sample,
    ))
}

impl CaptureScratch {
    pub(crate) fn observe(
        &mut self,
        plan: &PoseCapturePlan,
        tick: TickId,
        host: &super::RuntimeHost<impl GameBridge>,
        tick_ok: bool,
    ) -> PoseAttempt {
        let mut attempt = PoseAttempt {
            arm: None,
            rig: None,
            faults: None,
            trace_seq: 0,
            tick,
            solver_contact: None,
            coverage_complete: false,
            pose: None,
            axis_world_m: None,
            obstacle_scan_tick: None,
            failure: None,
        };
        let result = if tick_ok {
            resolve_query(plan, tick, &host.runner, &host.main_snapshot).and_then(|(q, contact)| {
                attempt.solver_contact = Some(contact);
                let result = self.measure(plan, q, &host.bridge, &mut attempt);
                if attempt.pose.is_some() {
                    attempt.arm = host
                        .runner
                        .solved_right_arm(q.scene_id, q.player, tick)
                        .map(|(wrist_clamped, elbow_twist_deg)| ArmSolve {
                            diagnostic: host.runner.arm_diagnostic(q.scene_id, q.player, tick, false),
                            tick,
                            wrist_clamped,
                            elbow_twist_deg,
                        });
                    self.bindings = RigBindings::default();
                    attempt.rig = host.bridge.observe_capture_rig(&q, &mut self.bindings);
                }
                result
            })
        } else {
            Err(CaptureFailure::TickFailed)
        };
        attempt.failure = result.err();
        attempt
    }

    fn measure(
        &mut self,
        plan: &PoseCapturePlan,
        query: PoseQuery,
        bridge: &impl GameBridge,
        attempt: &mut PoseAttempt,
    ) -> Result<(), CaptureFailure> {
        use CaptureFailure::*;
        self.boxes.clear();
        self.perception.clear_in_place();
        let pose = bridge.observe_capture_pose(&query).ok_or(PoseUnavailable)?;
        if pose.query.tick != query.tick {
            return Err(Stale);
        }
        if pose.query != query {
            return Err(InvalidPose);
        }
        let axis = plan.world_axis(&pose).ok_or(InvalidPose)?;
        attempt.pose = Some(pose);
        attempt.axis_world_m = Some(axis);
        for object in &plan.objects {
            let b = bridge.observe_fixed_box(object.raw).ok_or(BoxUnavailable)?;
            if b.tick != query.tick {
                return Err(Stale);
            }
            if b.raw != object.raw || b.model_hash != object.model_hash {
                return Err(BoxMismatch);
            }
            self.boxes.push(b);
            self.perception.obstacles.push(WorldObstacle {
                kind: ObstacleKind::StaticWorld,
                center_world: b.center_world,
                half_extents: b.half_extents,
                rotation: b.rotation,
                ..Default::default()
            });
        }
        self.perception.tick = query.tick;
        self.perception.obstacle_scan_tick = self.boxes.first().map(|b| b.tick);
        self.perception.obstacle_scan_evidence = ObstacleScanEvidence::VerifiedFixedBoxes {
            expected: plan.expected_boxes,
        };
        self.perception
            .strict_obstacles_at(query.tick)
            .ok_or(IncompleteCoverage)?;
        attempt.obstacle_scan_tick = self.perception.obstacle_scan_tick;
        Ok(())
    }
}
