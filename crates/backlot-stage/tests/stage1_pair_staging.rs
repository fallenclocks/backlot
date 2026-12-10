//! Stage-1 approach -> Stage-2 pair-align staging regressions.
//!
//! Every test drives a real `SceneRunner` against the `MockBridge` and checks what the runner
//! commands while one actor walks to the other and the pair is locked and blended into place:
//! the actor nobody tasked to walk is never slid while frozen, a stale open-island centre never
//! drags the locked pair, arrival is measured against the stage separation, navigation is not
//! re-issued to an unchanged destination, and the approach timeout follows the walk length.

use std::collections::BTreeMap;

use backlot_bridge::{
    hash_canonical_str,
    mock::MockObstacle,
    perception::{ActorTerrainPerception, ObstacleKind},
    EntityHandle, GameBridge, InternedId, MockBridge, SceneCommand, SkeletonMetrics,
    StampedCommand, TickId, TransformPod, WorldSnapshot,
};
use backlot_stage::{
    compute_pair_torso_separation_delta_m, parse_manifest_toml, ActorContextView, CoreMeter,
    ManifestManager, RelMetric, ScenePhase, SceneRunner, WillingnessResult,
};
use glam::{Quat, Vec3};

const DT: f32 = 1.0 / 60.0;

struct Ctx;

impl ActorContextView for Ctx {
    fn tick(&self) -> TickId {
        1
    }
    fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
        Some(0.5)
    }
    fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> {
        None
    }
    fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool {
        false
    }
    fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
        0.5
    }
    fn evaluate_willingness(
        &self,
        _: EntityHandle,
        _: &[EntityHandle],
        _: &[InternedId],
    ) -> WillingnessResult {
        WillingnessResult {
            accepted: true,
            score: 1.0,
            reason_tag: 0,
        }
    }
}

/// Face-to-face pair scene (`pair_align_facing`) with `roles` (first two get clips).
fn facing_pair_pack(pack_id: &str, approach_extra: &str, roles: &[&str]) -> String {
    let mut toml = format!(
        r#"
schema_version = 1

[pack]
id = "{pack_id}"
name = "Stage1 Pair Staging"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "pair"
display_name = "Pair"
entry_node = "hold"
allowed_anchors = ["open_ground"]

[scenes.approach]
pair_align_facing = true
capture_radius_m = 1.25
pair_separation_m = 0.645
warp_duration_sec = 0.50
{approach_extra}
"#
    );
    for slot in roles {
        toml.push_str(&format!("\n[[scenes.roles]]\nslot = \"{slot}\"\n"));
    }
    toml.push_str(
        r#"
[[scenes.nodes]]
id = "hold"
duration_sec = 4.0
looping = true
"#,
    );
    for (i, slot) in roles.iter().take(2).enumerate() {
        toml.push_str(&format!(
            r#"
  [[scenes.nodes.clips]]
  role = "{slot}"
  anim_dict = "a@b"
  anim_clip = "c{i}"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#
        ));
    }
    toml
}

fn stage_sep() -> f32 {
    let skel = SkeletonMetrics::preset_average();
    0.645 + compute_pair_torso_separation_delta_m(skel, skel)
}

struct Harness {
    manager: ManifestManager,
    runner: SceneRunner,
    bridge: MockBridge,
    world: WorldSnapshot,
    sid: u64,
    tick: u64,
    cmds: Vec<SceneCommand>,
}

impl Harness {
    fn start(pack_id: &str, toml: &str, bridge: MockBridge, roles: &[(&str, EntityHandle)]) -> Self {
        let pack = parse_manifest_toml(toml).expect("manifest parses");
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let bindings: BTreeMap<String, EntityHandle> =
            roles.iter().map(|&(s, h)| (s.to_string(), h)).collect();
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str(&format!("{pack_id}:pair")),
                bindings,
                None,
                &mut init_cmds,
            )
            .expect("scene starts");
        let mut h = Self {
            manager,
            runner,
            bridge,
            world: WorldSnapshot::with_capacity(4, 64, 1, 1),
            sid,
            tick: 0,
            cmds: Vec::new(),
        };
        h.execute(&init_cmds);
        h
    }

    fn execute(&mut self, cmds: &[SceneCommand]) {
        let stamped: Vec<_> = cmds
            .iter()
            .cloned()
            .map(|command| StampedCommand {
                issued_tick: self.tick,
                command,
            })
            .collect();
        self.bridge.execute_commands(self.tick, &stamped);
    }

    /// One runner tick: capture, let `edit` adjust the snapshot, tick, then execute every command
    /// `keep` accepts on the mock bridge. Returns this tick's commands.
    fn step(
        &mut self,
        edit: impl FnOnce(&mut WorldSnapshot),
        keep: impl Fn(&SceneCommand) -> bool,
    ) -> Vec<SceneCommand> {
        self.tick += 1;
        self.bridge.capture_snapshot(self.tick, &mut self.world);
        self.world.delta_sec = DT;
        edit(&mut self.world);
        self.cmds.clear();
        self.runner
            .tick(&mut self.manager, &self.world, &Ctx, &mut self.cmds);
        let cmds = std::mem::take(&mut self.cmds);
        let kept: Vec<_> = cmds.iter().filter(|c| keep(c)).cloned().collect();
        self.execute(&kept);
        cmds
    }

    fn playing(&self) -> bool {
        matches!(self.runner.scene_phase(self.sid), Some(ScenePhase::Playing))
    }

    fn snap_pos(&self, h: EntityHandle) -> Vec3 {
        self.world
            .actors
            .iter()
            .find(|a| a.handle == h)
            .expect("actor in snapshot")
            .root
            .position_vec3()
    }
}

fn root_cmds_for(cmds: &[SceneCommand], h: EntityHandle) -> impl Iterator<Item = Vec3> + '_ {
    cmds.iter().filter_map(move |c| match c {
        SceneCommand::SetActorRootTransform {
            actor, position, ..
        } if *actor == h => Some(Vec3::from_array(*position)),
        _ => None,
    })
}

fn facing(pos: Vec3, yaw: f32) -> TransformPod {
    TransformPod::from_glam(pos, Quat::from_rotation_z(yaw))
}

/// Largest horizontal+vertical distance of any commanded root position from `from` over the
/// Stage-2 entry window (`ticks` ticks after entering `Playing`), plus the entry snapshot.
struct BlendDisplacement {
    partner_max_m: f32,
    mover_max_m: f32,
}

fn measure_blend(
    h: &mut Harness,
    mover: EntityHandle,
    partner: EntityHandle,
    partner_ref: Vec3,
    first_cmds: &[SceneCommand],
    ticks: u32,
) -> BlendDisplacement {
    let mover_ref = h.snap_pos(mover);
    let mut out = BlendDisplacement {
        partner_max_m: 0.0,
        mover_max_m: 0.0,
    };
    let fold = |cmds: &[SceneCommand], out: &mut BlendDisplacement| {
        for p in root_cmds_for(cmds, partner) {
            out.partner_max_m = out.partner_max_m.max(p.distance(partner_ref));
        }
        for p in root_cmds_for(cmds, mover) {
            out.mover_max_m = out.mover_max_m.max(p.distance(mover_ref));
        }
    };
    fold(first_cmds, &mut out);
    for _ in 0..ticks {
        let cmds = h.step(|_| {}, |_| true);
        fold(&cmds, &mut out);
    }
    out
}

/// Defect 2: arrival used the capture radius (1.25 m) while the stage separation is 0.645 m, so
/// the walk stopped ~0.6 m short and the align blend slid the frozen, never-tasked partner.
#[test]
fn walk_ends_at_stage_separation_and_align_leaves_the_partner_in_place() {
    let pack_id = "acme.stage1-walk";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    bridge.set_world_perception_enabled(false);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    let targ_start = Vec3::new(0.0, -3.0, 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );

    let mut entry_cmds = None;
    for _ in 0..600 {
        let cmds = h.step(|_| {}, |_| true);
        if h.playing() {
            entry_cmds = Some(cmds);
            break;
        }
    }
    let entry_cmds = entry_cmds.expect("scene must enter Playing");
    assert!(h.runner.drain_approach_failures().is_empty());
    let entry_dist = h.snap_pos(h_init).distance(h.snap_pos(h_targ));
    assert!(
        (entry_dist - stage_sep()).abs() <= 0.10,
        "the walk must end at the stage separation {:.3} m, entered at {entry_dist:.3} m",
        stage_sep()
    );

    let d = measure_blend(&mut h, h_init, h_targ, targ_start, &entry_cmds, 45);
    assert!(
        d.partner_max_m <= 0.005,
        "the stationary partner must not be slid while locked: {:.3} m",
        d.partner_max_m
    );
    assert!(
        d.mover_max_m <= 0.10,
        "the mover's residual correction must stay small: {:.3} m",
        d.mover_max_m
    );
    let final_sep = Vec3::from_array(h.bridge.actor_root(h_init).unwrap().position)
        .distance(Vec3::from_array(h.bridge.actor_root(h_targ).unwrap().position));
    assert!((final_sep - stage_sep()).abs() <= 0.02, "final sep {final_sep:.3}");
}

/// A live ped whose steering stalls short of the stage separation must still hand off to Stage 2
/// (no timeout), and the residual must be applied to the mover, never to the partner.
#[test]
fn stalled_short_walk_hands_off_and_the_mover_takes_the_residual() {
    let pack_id = "acme.stage1-stall";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    bridge.set_world_perception_enabled(false);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    let targ_start = Vec3::new(0.0, -3.0, 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );

    // Walk until 1.10 m short (well outside the 0.725 m arrival band), then the ped stops and
    // ignores every further navigation task.
    let mut stalled_at: Option<u64> = None;
    let mut entry: Option<(u64, Vec<SceneCommand>)> = None;
    for _ in 0..600 {
        let stalled = stalled_at.is_some();
        let cmds = h.step(
            |_| {},
            |c| !(stalled && matches!(c, SceneCommand::NavigateToAnchor { actor, .. } if *actor == h_init)),
        );
        if h.playing() {
            entry = Some((h.tick, cmds));
            break;
        }
        if stalled_at.is_none() {
            let p = Vec3::from_array(h.bridge.actor_root(h_init).unwrap().position);
            if p.distance(targ_start) <= 1.10 {
                stalled_at = Some(h.tick);
                h.execute(&[SceneCommand::CancelNavigation { actor: h_init }]);
            }
        }
    }
    let stalled_at = stalled_at.expect("mover reached the stall point");
    let (entry_tick, entry_cmds) = entry.expect("a stalled ped must hand off to Stage 2");
    assert!(h.runner.drain_approach_failures().is_empty());
    assert!(
        entry_tick - stalled_at <= 45,
        "stall handoff took {} ticks",
        entry_tick - stalled_at
    );
    let d = measure_blend(&mut h, h_init, h_targ, targ_start, &entry_cmds, 45);
    assert!(
        d.partner_max_m <= 0.005,
        "the partner must stay put when the mover stalls short: {:.3} m",
        d.partner_max_m
    );
    let final_init = Vec3::from_array(h.bridge.actor_root(h_init).unwrap().position);
    assert!(
        (final_init.distance(targ_start) - stage_sep()).abs() <= 0.02,
        "the mover must close the residual: {final_init:?}"
    );
}

/// Defect 1: the open-island centre was planned around the pre-approach midpoint, stored for
/// shifts > 0.15 m but only walked to beyond 1.20 m, and the align step then snapped the
/// post-approach pair onto it whenever within 2.0 m, dragging both frozen actors.
#[test]
fn stale_open_island_centre_never_drags_the_locked_pair() {
    let pack_id = "acme.stage1-island";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    // A post sitting on the pre-approach midpoint `(0, -1.5)`: the place the pair will actually
    // stand (beside the target at `(0, -3)`) is clear.
    bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::StaticWorld,
        [0.0, -1.2, 0.5],
        [0.15, 0.15, 0.5],
    )]);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    let targ_start = Vec3::new(0.0, -3.0, 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );

    let mut entry_cmds = None;
    for _ in 0..600 {
        let cmds = h.step(|_| {}, |_| true);
        if h.playing() {
            entry_cmds = Some(cmds);
            break;
        }
    }
    let entry_cmds = entry_cmds.expect("scene must enter Playing");
    let d = measure_blend(&mut h, h_init, h_targ, targ_start, &entry_cmds, 45);
    assert!(
        d.partner_max_m <= 0.005,
        "the locked partner must not be dragged toward a stale island: {:.3} m",
        d.partner_max_m
    );
    assert!(
        d.mover_max_m <= 0.10,
        "the locked mover must not be dragged toward a stale island: {:.3} m",
        d.mover_max_m
    );
}

/// Defect 3: the align step blended into the paired staging solver's placement without reading
/// its `obstruction_free` flag. Here a cart is parked where the pair will stand after the walk
/// was planned: the pair must be re-planned onto open ground, never blended into the cart.
#[test]
fn obstructed_stage_placement_is_replanned_instead_of_blended_into() {
    let pack_id = "acme.stage1-obstructed";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    let targ_start = Vec3::new(0.0, -3.0, 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );
    // Tick 1 plans the walk on open ground; then the cart appears over the stage spot.
    h.step(|_| {}, |_| true);
    assert!(!h.playing());
    let cart_c = Vec3::new(0.0, -2.68, 0.6);
    let cart_he = Vec3::new(0.6, 0.6, 0.6);
    h.bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::StaticWorld,
        cart_c.to_array(),
        cart_he.to_array(),
    )]);

    let mut partner_tasked = false;
    let mut placements: Vec<(EntityHandle, Vec3)> = Vec::new();
    for _ in 0..(20.0 / DT) as u32 {
        let cmds = h.step(|_| {}, |_| true);
        for c in &cmds {
            match c {
                SceneCommand::NavigateToAnchor { actor, .. } if *actor == h_targ => {
                    partner_tasked = true;
                }
                SceneCommand::SetActorRootTransform {
                    actor, position, ..
                } if *actor == h_init || *actor == h_targ => {
                    placements.push((*actor, Vec3::from_array(*position)));
                }
                _ => {}
            }
        }
        if h.playing() && placements.len() >= 40 {
            break;
        }
    }
    assert!(h.playing(), "the re-planned pair must reach Stage 2");
    assert!(!placements.is_empty());
    for (actor, p) in &placements {
        let dx = ((p.x - cart_c.x).abs() - cart_he.x).max(0.0);
        let dy = ((p.y - cart_c.y).abs() - cart_he.y).max(0.0);
        assert!(
            dx.hypot(dy) >= 0.29,
            "{actor:?} commanded into the cart footprint at {p:?}"
        );
    }
    assert!(h.runner.drain_approach_failures().is_empty());
    assert!(partner_tasked, "the re-plan must walk both actors to the new island");
}

/// Defect 4: with 3+ roles the align partner was the first non-initiator in slot-name order,
/// while its position and skeleton came from `roles[1]`.
#[test]
fn third_role_sorting_first_is_not_blended_into_the_partner_slot() {
    let pack_id = "acme.stage1-three";
    let toml = facing_pair_pack(pack_id, "", &["zz_initiator", "yy_target", "aa_third"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    bridge.set_world_perception_enabled(false);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    // Already standing (almost) at the stage separation: no walk.
    let targ_start = Vec3::new(0.0, -(stage_sep() + 0.05), 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let h_third = bridge.spawn_actor(3, facing(Vec3::new(2.0, 0.0, 0.0), 0.0), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[
            ("zz_initiator", h_init),
            ("yy_target", h_targ),
            ("aa_third", h_third),
        ],
    );
    for _ in 0..60 {
        h.step(|_| {}, |_| true);
    }
    assert!(h.playing(), "scene must enter Playing");
    let targ = Vec3::from_array(h.bridge.actor_root(h_targ).unwrap().position);
    let third = Vec3::from_array(h.bridge.actor_root(h_third).unwrap().position);
    let init = Vec3::from_array(h.bridge.actor_root(h_init).unwrap().position);
    assert!(
        targ.distance(targ_start) <= 0.005,
        "roles[1] must be the align partner and stay put: {targ:?}"
    );
    assert!(
        (init.distance(targ) - stage_sep()).abs() <= 0.02,
        "the initiator must be staged against roles[1]"
    );
    assert!(
        third.distance(targ) >= 0.5,
        "the third role must not be blended into the partner's slot: {third:?} vs {targ:?}"
    );
}

/// Defect 7: once inside straight-line range the approach re-issued `NavigateToAnchor` on every
/// 0.45 s repath because destinations were compared with exact float equality.
#[test]
fn close_range_repaths_do_not_reissue_navigation_to_an_unchanged_destination() {
    let pack_id = "acme.stage1-repath";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    bridge.set_world_perception_enabled(false);
    // A diagonal approach from just beyond straight-line range (1.8 m).
    let dir = Vec3::new(0.6, -0.8, 0.0);
    let targ_start = dir * 2.0;
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, 0.0), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );

    // The ped creeps at 0.25 m/s on a line 0.4 m beside the direct one, like a steering ped, so
    // the recomputed destination drifts by millimetres between repaths (the test moves it;
    // navigation is recorded only).
    let speed = 0.25f32;
    let mut pos = Vec3::new(0.8, 0.6, 0.0) * 0.4;
    let mut dests: Vec<Vec3> = Vec::new();
    for _ in 0..900 {
        let p = pos;
        let cmds = h.step(
            |w| {
                if let Some(a) = w.actors.iter_mut().find(|a| a.handle == h_init) {
                    a.root.position = p.to_array();
                    a.velocity = (dir * speed).to_array();
                }
            },
            |c| !matches!(c, SceneCommand::NavigateToAnchor { .. }),
        );
        for c in &cmds {
            if let SceneCommand::NavigateToAnchor {
                actor,
                target_world,
                ..
            } = c
            {
                if *actor == h_init {
                    dests.push(Vec3::from_array(*target_world));
                }
            }
        }
        if h.playing() {
            break;
        }
        pos += dir * (speed * DT);
    }
    assert!(h.playing(), "scene must enter Playing");
    assert!(h.runner.drain_approach_failures().is_empty());
    let reissues = dests
        .windows(2)
        .filter(|w| w[0].distance(w[1]) <= 0.02)
        .count();
    // One re-issue to the same point is the navmesh -> straight-line task switch.
    assert!(
        reissues <= 1,
        "navigation re-issued {reissues} times to an unchanged destination: {dests:?}"
    );
}

/// Defect 5: the approach timeout was the pack's fixed 6 s whatever the walk length, so an 8 m
/// approach with a navmesh detour was aborted mid-stride.
#[test]
fn long_detour_approach_is_not_aborted_by_the_fixed_timeout() {
    let pack_id = "acme.stage1-detour";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    bridge.set_world_perception_enabled(false);
    let targ_start = Vec3::new(0.0, -8.0, 0.0);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );

    // Detour: 3 m sideways, then straight to the stage slot, at 1.2 m/s (~9 s in total).
    let speed = 1.2f32;
    let waypoint = Vec3::new(3.0, 0.0, 0.0);
    let mut pos = Vec3::ZERO;
    let mut leg_two = false;
    let mut entered = false;
    for _ in 0..(20.0 / DT) as u32 {
        let goal = if leg_two {
            let to_targ = (targ_start - pos).normalize();
            targ_start - to_targ * stage_sep()
        } else {
            waypoint
        };
        let to_goal = goal - pos;
        let step = (speed * DT).min(to_goal.length());
        let vel = if step > 1e-4 {
            to_goal.normalize() * speed
        } else {
            Vec3::ZERO
        };
        let p = pos;
        h.step(
            |w| {
                if let Some(a) = w.actors.iter_mut().find(|a| a.handle == h_init) {
                    a.root.position = p.to_array();
                    a.velocity = vel.to_array();
                }
            },
            |c| !matches!(c, SceneCommand::NavigateToAnchor { .. }),
        );
        if h.playing() {
            entered = true;
            break;
        }
        assert!(
            h.runner.scene_phase(h.sid).is_some(),
            "approach aborted after {:.2} s at {pos:?}",
            h.tick as f32 * DT
        );
        if step > 1e-4 {
            pos += to_goal.normalize() * step;
        }
        if !leg_two && pos.distance(waypoint) <= 1e-3 {
            leg_two = true;
        }
    }
    assert!(entered, "an 8 m detour approach must reach Stage 2");
    assert!(h.runner.drain_approach_failures().is_empty());
}

/// Defect 5 (abort path): an open-island relocate tasks both actors; when it times out every
/// tasked actor's navigation is cancelled, not only the mover's.
#[test]
fn relocate_timeout_cancels_navigation_for_every_tasked_actor() {
    let pack_id = "acme.stage1-relocate-abort";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    // A wall right beside the pair: their midpoint lacks the 0.80 m open-island clearance.
    bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::Wall,
        [0.5, -0.32, 1.0],
        [0.15, 0.60, 1.0],
    )]);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    let targ_start = Vec3::new(0.0, -stage_sep(), 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );

    let mut tasked = (false, false);
    let mut abort_cmds = None;
    for _ in 0..(15.0 / DT) as u32 {
        // Neither ped ever moves.
        let cmds = h.step(|_| {}, |c| !matches!(c, SceneCommand::NavigateToAnchor { .. }));
        for c in &cmds {
            if let SceneCommand::NavigateToAnchor { actor, .. } = c {
                tasked.0 |= *actor == h_init;
                tasked.1 |= *actor == h_targ;
            }
        }
        assert!(!h.playing(), "a relocate nobody walked must not enter Stage 2");
        if h.runner.scene_phase(h.sid).is_none() {
            abort_cmds = Some(cmds);
            break;
        }
    }
    assert!(tasked.0 && tasked.1, "the relocate must task both actors");
    let abort_cmds = abort_cmds.expect("the relocate must time out");
    assert_eq!(h.runner.drain_approach_failures().len(), 1);
    for actor in [h_init, h_targ] {
        assert!(
            abort_cmds.iter().any(|c| matches!(
                c,
                SceneCommand::CancelNavigation { actor: a } if *a == actor
            )),
            "abort must cancel navigation for {actor:?}"
        );
    }
}

/// Defect 6 (no perception): the partner's destination height was forced to the initiator's
/// whenever the two differed by <= 0.35 m.
#[test]
fn align_keeps_each_actor_on_its_own_height_without_perception() {
    let pack_id = "acme.stage1-height";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    bridge.set_world_perception_enabled(false);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    let targ_start = Vec3::new(0.0, -(stage_sep() + 0.05), 0.25);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );
    let mut targ_z: Vec<f32> = Vec::new();
    for _ in 0..60 {
        let cmds = h.step(|_| {}, |_| true);
        targ_z.extend(root_cmds_for(&cmds, h_targ).map(|p| p.z));
    }
    assert!(h.playing());
    assert!(!targ_z.is_empty(), "the target is anchored by the align blend");
    assert!(
        targ_z.iter().all(|z| (z - 0.25).abs() <= 0.005),
        "the target must stay on its own height: {targ_z:?}"
    );
}

/// Defect 6 (perception): the stage slope was averaged over every perceived actor, so steep
/// ground under bystanders tilted / re-oriented the scene's own pair on flat ground.
#[test]
fn bystander_terrain_does_not_reorient_the_staged_pair() {
    let pack_id = "acme.stage1-bystander";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    // Any obstacle switches the align step onto the perception path; this one is far away.
    bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::StaticWorld,
        [9.0, 9.0, 0.5],
        [0.2, 0.2, 0.5],
    )]);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, true);
    let targ_start = Vec3::new(0.0, -(stage_sep() + 0.05), 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );
    // Three bystanders on a 30 degree bank falling along the pair axis (contour across it).
    let steep = {
        let s = 30.0f32.to_radians();
        [0.0, s.sin(), s.cos()]
    };
    let mut yaws: Vec<f32> = Vec::new();
    let mut positions: Vec<Vec3> = Vec::new();
    for _ in 0..60 {
        let cmds = h.step(
            |w| {
                let Some(template) = w.world_perception.actor_terrain.first().copied() else {
                    return;
                };
                for raw in 100..103u32 {
                    let mut t: ActorTerrainPerception = template;
                    t.actor = EntityHandle::new(raw, 1);
                    t.avg_normal = steep;
                    w.world_perception.actor_terrain.push(t);
                }
            },
            |_| true,
        );
        for c in &cmds {
            if let SceneCommand::SetActorRootTransform {
                actor,
                position,
                rotation,
                ..
            } = c
            {
                if *actor == h_init || *actor == h_targ {
                    let fwd = Quat::from_array(*rotation) * Vec3::NEG_Y;
                    let yaw = fwd.x.atan2(-fwd.y);
                    yaws.push(if *actor == h_init {
                        yaw
                    } else {
                        yaw - std::f32::consts::PI
                    });
                    positions.push(Vec3::from_array(*position));
                }
            }
        }
    }
    assert!(h.playing());
    assert!(!yaws.is_empty());
    for yaw in &yaws {
        let wrapped = (yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        assert!(
            wrapped.abs() <= 1.0f32.to_radians(),
            "bystander slope must not re-orient the pair: yaw {:.2} deg",
            wrapped.to_degrees()
        );
    }
    assert!(
        positions.iter().all(|p| p.z.abs() <= 0.01),
        "flat-ground pair must stay on flat ground: {positions:?}"
    );
}
