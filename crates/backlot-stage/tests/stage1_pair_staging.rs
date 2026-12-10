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
    perception::{ActorTerrainPerception, ObstacleKind, WorldObstacle},
    EntityHandle, GameBridge, InternedId, MockBridge, SceneCommand, SkeletonMetrics,
    StampedCommand, TickId, TransformPod, WorldSnapshot,
};
use backlot_stage::{
    compute_pair_torso_separation_delta_m, parse_manifest_toml, ActorContextView, CoreMeter,
    ManifestManager, RelMetric, ScenePhase, SceneRunner, WillingnessResult,
};
use glam::{Quat, Vec2, Vec3};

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
    // Not the player: a Stage-2 re-plan never tasks the player to walk (729b764 had none).
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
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
/// tasked actor's navigation is cancelled, not only the mover's. The island is 1.5 m away: a
/// long relocate nobody walks must still time out (see the short-relocate test below).
#[test]
fn relocate_timeout_cancels_navigation_for_every_tasked_actor() {
    // Neither actor is the player: the player is never relocated after the approach starts.
    let (mut h, h_init, h_targ) = boxed_in_pair("acme.stage1-relocate-abort");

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

/// A short relocate (an island shift 729b764 never walked) that neither ped starts must not cost
/// the scene: it hands off after the no-start wait and the pair is staged where it stands, with
/// the partner untouched and both walk tasks cancelled.
#[test]
fn short_relocate_nobody_walks_starts_where_the_pair_stands() {
    let pack_id = "acme.stage1-relocate-refused";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    // A wall right beside the pair: their midpoint lacks the 0.80 m open-island clearance, and
    // the nearest open island is well under 1.20 m away.
    bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::Wall,
        [0.5, -0.32, 1.0],
        [0.15, 0.60, 1.0],
    )]);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let targ_start = Vec3::new(0.0, -stage_sep(), 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );

    let mut tasked = (false, false);
    let mut island_shift_m = 0.0f32;
    let mid = Vec2::new(0.0, -0.5 * stage_sep());
    let mut entry = None;
    let mut entry_sec = 0.0;
    for tick in 0..(15.0 / DT) as u32 {
        // Neither ped ever takes the walk.
        let cmds = h.step(|_| {}, |c| !matches!(c, SceneCommand::NavigateToAnchor { .. }));
        tasked.0 |= navs_to(&cmds, h_init).next().is_some();
        tasked.1 |= navs_to(&cmds, h_targ).next().is_some();
        if let (Some(a), Some(b)) = (navs_to(&cmds, h_init).last(), navs_to(&cmds, h_targ).last()) {
            island_shift_m = island_shift_m.max((0.5 * (xy(a) + xy(b))).distance(mid));
        }
        if h.playing() {
            entry = Some(cmds);
            entry_sec = tick as f32 * DT;
            break;
        }
        assert!(
            h.runner.scene_phase(h.sid).is_some(),
            "a short relocate nobody walked must not abort the scene"
        );
    }
    assert!(tasked.0 && tasked.1, "the relocate must task both actors");
    assert!(
        island_shift_m > 0.30 && island_shift_m < 1.20,
        "the test needs a short relocate, got a {island_shift_m:.2} m shift"
    );
    let entry = entry.expect("the pair must be staged where it stands");
    // Two partner re-tasks on the 0.45 s throttle, then the 0.75 s no-start wait (1.65 s). A wait
    // per re-plan would take three times as long.
    assert!(
        entry_sec <= 2.0,
        "one no-start wait, not one per re-plan: entered after {entry_sec:.2} s"
    );
    assert!(h.runner.drain_approach_failures().is_empty());
    for actor in [h_init, h_targ] {
        assert!(
            entry.iter().any(|c| matches!(
                c,
                SceneCommand::CancelNavigation { actor: a } if *a == actor
            )),
            "entering Playing must cancel the refused walk of {actor:?}"
        );
    }
    let t = trace_align(&mut h, h_init, h_targ, &entry, 90, &no_edit);
    assert_align(&t, "refused short relocate");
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

// ------------------------------------------------------------------------------------------------
// Review follow-ups. Every scenario below runs with NON-EMPTY perception (actor terrain from the
// mock bridge plus the obstacles each test adds), which is what the live game always reports.

/// Walk speed (m/s) of the default `move_speed = "walk"` approach.
const WALK_MPS: f32 = 1.45;

fn xy(v: Vec3) -> Vec2 {
    Vec2::new(v.x, v.y)
}

fn no_edit(_: &mut WorldSnapshot) {}

fn keep_all(_: &SceneCommand) -> bool {
    true
}

/// What the runner commanded from the Stage-2 entry tick through the end of the align blend.
struct AlignTrace {
    partner_ref: Vec3,
    mover_ref: Vec3,
    /// Largest horizontal distance of any commanded partner root from where it stood at entry.
    partner_max_xy_m: f32,
    /// Last commanded mover root (the entry snapshot when none was commanded).
    mover_final: Vec3,
    /// Fastest horizontal glide (m/s) between consecutive commanded mover roots.
    mover_max_speed_mps: f32,
}

impl AlignTrace {
    /// Where the mover must end up: the stage separation from the partner along the axis the
    /// pair stood on when Stage 2 was entered.
    fn predicted_mover_xy(&self) -> Vec2 {
        let axis = (xy(self.partner_ref) - xy(self.mover_ref)).normalize_or(Vec2::NEG_Y);
        xy(self.partner_ref) - axis * stage_sep()
    }
}

/// Record every root command from the entry tick (`entry_cmds`) and `ticks` further ticks.
fn trace_align(
    h: &mut Harness,
    mover: EntityHandle,
    partner: EntityHandle,
    entry_cmds: &[SceneCommand],
    ticks: u32,
    edit: &dyn Fn(&mut WorldSnapshot),
) -> AlignTrace {
    let partner_ref = h.snap_pos(partner);
    let mover_ref = h.snap_pos(mover);
    let mut t = AlignTrace {
        partner_ref,
        mover_ref,
        partner_max_xy_m: 0.0,
        mover_final: mover_ref,
        mover_max_speed_mps: 0.0,
    };
    let fold = |cmds: &[SceneCommand], t: &mut AlignTrace| {
        for p in root_cmds_for(cmds, partner) {
            t.partner_max_xy_m = t.partner_max_xy_m.max(xy(p).distance(xy(partner_ref)));
        }
        if let Some(p) = root_cmds_for(cmds, mover).last() {
            let speed = xy(p).distance(xy(t.mover_final)) / DT;
            t.mover_max_speed_mps = t.mover_max_speed_mps.max(speed);
            t.mover_final = p;
        }
    };
    fold(entry_cmds, &mut t);
    for _ in 0..ticks {
        let cmds = h.step(edit, keep_all);
        fold(&cmds, &mut t);
    }
    t
}

/// The partner never leaves where it stood (5 mm), and the mover is blended exactly as far as
/// the geometry predicts: onto the stage separation along the pair's own axis.
fn assert_align(t: &AlignTrace, what: &str) {
    assert!(
        t.partner_max_xy_m <= 0.005,
        "{what}: the locked partner was moved {:.4} m",
        t.partner_max_xy_m
    );
    let predicted = t.predicted_mover_xy();
    let err = xy(t.mover_final).distance(predicted);
    assert!(
        err <= 0.005,
        "{what}: mover ended {err:.4} m from its predicted slot {predicted:?} (final {:?})",
        t.mover_final
    );
    let expected = (xy(t.partner_ref).distance(xy(t.mover_ref)) - stage_sep()).abs();
    let moved = xy(t.mover_final).distance(xy(t.mover_ref));
    assert!(
        (moved - expected).abs() <= 0.005,
        "{what}: mover blend displacement {moved:.4} m, geometry predicts {expected:.4} m"
    );
}

/// Tick until the scene enters `Playing` (returning that tick's commands) or ends.
fn run_to_playing(
    h: &mut Harness,
    max_ticks: u32,
    edit: &dyn Fn(&mut WorldSnapshot),
    keep: &dyn Fn(&SceneCommand) -> bool,
    mut seen: impl FnMut(&[SceneCommand]),
) -> Option<Vec<SceneCommand>> {
    for _ in 0..max_ticks {
        let cmds = h.step(edit, keep);
        seen(&cmds);
        if h.playing() {
            return Some(cmds);
        }
        // The scene ended (aborted) before reaching Stage 2.
        h.runner.scene_phase(h.sid)?;
    }
    None
}

fn navs_to(cmds: &[SceneCommand], who: EntityHandle) -> impl Iterator<Item = Vec3> + '_ {
    cmds.iter().filter_map(move |c| match c {
        SceneCommand::NavigateToAnchor {
            actor,
            target_world,
            ..
        } if *actor == who => Some(Vec3::from_array(*target_world)),
        _ => None,
    })
}

fn wall(center: [f32; 3], half: [f32; 3]) -> WorldObstacle {
    WorldObstacle {
        entity: None,
        kind: ObstacleKind::Wall,
        center_world: center,
        half_extents: half,
        rotation: [0.0, 0.0, 0.0, 1.0],
        nearest_dist_m: 0.25,
        normal_toward_actor: [0.0, 1.0, 0.0],
    }
}

/// Review defect 1 (slope): actor terrain under both scene actors on an 11 degree slope whose
/// contour crosses the pair axis at 30 degrees. The align step rotated the pair onto the contour
/// inside the blend, sliding and swinging the locked partner. The partner must stay where it
/// stands; contour alignment is done by ending the mover's walk on the partner's contour line.
#[test]
fn sloped_ground_keeps_the_partner_and_ends_the_walk_on_its_contour() {
    let pack_id = "acme.stage1-slope";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    let (slope, uphill) = (11.0f32.to_radians(), 30.0f32.to_radians());
    bridge.set_terrain_slope_deg_toward(11.0, 30.0);
    let n = Vec3::new(
        -slope.sin() * uphill.cos(),
        -slope.sin() * uphill.sin(),
        slope.cos(),
    );
    let ground = move |x: f32, y: f32| -(n.x * x + n.y * y) / n.z;
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let targ_start = Vec3::new(0.0, -3.0, ground(0.0, -3.0));
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );
    // Peds walk on the slope: every root stays on the ground beneath it.
    let edit = move |w: &mut WorldSnapshot| {
        for a in w.actors.iter_mut() {
            a.root.position[2] = ground(a.root.position[0], a.root.position[1]);
        }
    };
    let entry = run_to_playing(&mut h, 900, &edit, &keep_all, |_| {})
        .expect("the sloped scene must reach Playing");
    assert!(h.runner.drain_approach_failures().is_empty());
    assert!(!h.world.world_perception.actor_terrain.is_empty());

    let axis = (xy(h.snap_pos(h_targ)) - xy(h.snap_pos(h_init))).normalize();
    let contour = Vec2::new(-uphill.sin(), uphill.cos());
    let off_deg = axis.dot(contour).abs().clamp(0.0, 1.0).acos().to_degrees();
    assert!(
        off_deg <= 8.0,
        "the walk must end on the partner's contour line: pair axis {off_deg:.1} deg off it"
    );
    let t = trace_align(&mut h, h_init, h_targ, &entry, 90, &edit);
    assert!(h.playing());
    assert_align(&t, "slope");
}

/// Review defects 1 + 3 (static obstacle): a wall 0.25 m behind the partner, wherever it stands.
/// The solver slid / rotated the locked pair off it, and once the re-plan budget was spent the
/// scene aborted although 729b764 started it. The partner must never be moved by the align step
/// and the scene must still start (with the placement anchored on the partner).
#[test]
fn wall_behind_the_partner_never_moves_it_and_the_scene_still_starts() {
    let pack_id = "acme.stage1-wall-behind";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let targ_start = Vec3::new(0.0, -3.0, 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );
    // The partner faces +Y (toward the mover); its back is to -Y.
    let edit = move |w: &mut WorldSnapshot| {
        let Some(p) = w
            .actors
            .iter()
            .find(|a| a.handle == h_targ)
            .map(|a| a.root.position_vec3())
        else {
            return;
        };
        w.world_perception
            .obstacles
            .push(wall([p.x, p.y - 0.25 - 0.10, 1.0], [0.8, 0.10, 1.0]));
    };
    let mut islands: Vec<Vec3> = Vec::new();
    let entry = run_to_playing(&mut h, (40.0 / DT) as u32, &edit, &keep_all, |cmds| {
        for p in navs_to(cmds, h_targ) {
            if islands.last().is_none_or(|q| q.distance(p) > 0.30) {
                islands.push(p);
            }
        }
    })
    .expect("an obstructed placement with no better island must still start the scene");
    assert!(h.runner.drain_approach_failures().is_empty());
    // The Stage-1 relocate plus both Stage-2 re-plans were spent before the scene started anyway.
    assert_eq!(islands.len(), 3, "relocate targets: {islands:?}");
    let t = trace_align(&mut h, h_init, h_targ, &entry, 90, &edit);
    assert!(h.playing());
    assert_align(&t, "wall behind partner");
}

/// Review defects 1 + 3 (bystander): a perceived ped 0.20 m beside the pair axis (centre 0.45 m
/// off it). It made the align solver offset / rotate the locked pair and the Stage-1 planner walk
/// both actors to an island. A ped walking past must neither relocate the pair nor move the
/// partner.
#[test]
fn bystander_ped_beside_the_pair_neither_relocates_nor_moves_the_partner() {
    let pack_id = "acme.stage1-ped";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let targ_start = Vec3::new(0.0, -3.0, 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );
    let edit = |w: &mut WorldSnapshot| {
        w.world_perception.obstacles.push(WorldObstacle {
            entity: Some(EntityHandle::new(77, 1)),
            kind: ObstacleKind::Ped,
            center_world: [0.45, -2.65, 0.9],
            half_extents: [0.25, 0.25, 0.9],
            rotation: [0.0, 0.0, 0.0, 1.0],
            nearest_dist_m: 0.2,
            normal_toward_actor: [-1.0, 0.0, 0.0],
        });
    };
    let mut partner_tasked = false;
    let entry = run_to_playing(&mut h, 900, &edit, &keep_all, |cmds| {
        partner_tasked |= navs_to(cmds, h_targ).next().is_some();
    })
    .expect("the scene must reach Playing");
    assert!(h.runner.drain_approach_failures().is_empty());
    assert!(!partner_tasked, "a bystander ped must not relocate the pair");
    let t = trace_align(&mut h, h_init, h_targ, &entry, 90, &edit);
    assert!(h.playing());
    assert_align(&t, "bystander ped");
}

/// Pair inside a block whose nearest open island lies 1.5 m along `+X`: returns the harness and
/// the two handles (neither is the player).
fn boxed_in_pair(pack_id: &str) -> (Harness, EntityHandle, EntityHandle) {
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    let targ_start = Vec3::new(0.0, -(stage_sep() + 0.05), 0.0);
    let mid_y = targ_start.y + 0.5 * stage_sep();
    bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::StaticWorld,
        [0.0, mid_y, 0.5],
        [0.5, 0.5, 0.5],
    )]);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );
    (h, h_init, h_targ)
}

/// Review defect 2: after an island relocate a pair that stalls up to 0.75 m short was treated as
/// arrived and its midpoint was snapped onto the island centre, dragging both locked actors.
/// Here both stop 0.6 m short: the stall hands off, the placement where they stand is clear, and
/// nobody is dragged toward the island.
#[test]
fn relocate_stalled_short_of_the_island_is_not_snapped_onto_it() {
    let (mut h, h_init, h_targ) = boxed_in_pair("acme.stage1-relocate-stall");
    let mut island_x = None;
    let mut stalled = false;
    let mut entry = None;
    for _ in 0..(20.0 / DT) as u32 {
        let block_nav = stalled;
        let cmds = h.step(no_edit, |c| {
            !(block_nav && matches!(c, SceneCommand::NavigateToAnchor { .. }))
        });
        if let Some(p) = navs_to(&cmds, h_targ).last() {
            island_x.get_or_insert(p.x);
        }
        if h.playing() {
            entry = Some(cmds);
            break;
        }
        assert!(h.runner.scene_phase(h.sid).is_some(), "the scene aborted");
        if !stalled && h.snap_pos(h_init).x >= 0.9 {
            stalled = true;
            h.execute(&[
                SceneCommand::CancelNavigation { actor: h_init },
                SceneCommand::CancelNavigation { actor: h_targ },
            ]);
        }
    }
    let island_x = island_x.expect("the boxed-in pair must be relocated");
    assert!((island_x - 1.5).abs() <= 0.05, "island at x = {island_x}");
    assert!(stalled, "the pair must have stalled");
    let entry = entry.expect("a stalled relocate must hand off to Stage 2");
    assert!(h.runner.drain_approach_failures().is_empty());
    let mid_x = 0.5 * (h.snap_pos(h_init).x + h.snap_pos(h_targ).x);
    assert!(
        island_x - mid_x >= 0.5,
        "the pair must have entered Stage 2 short of the island (mid x {mid_x})"
    );
    let t = trace_align(&mut h, h_init, h_targ, &entry, 90, &no_edit);
    assert_align(&t, "stalled relocate");
}

/// Review defect 4: a solo scene relocated to an open island enters `Playing` within 0.65 m of
/// the centre, while its actor is still walking; navigation was cancelled only for 2+ roles.
#[test]
fn solo_relocate_cancels_navigation_when_entering_playing() {
    let pack_id = "acme.stage1-solo";
    let toml = facing_pair_pack(pack_id, "", &["solo"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::Wall,
        [0.45, 0.0, 1.0],
        [0.15, 0.6, 1.0],
    )]);
    let h_solo = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let mut h = Harness::start(pack_id, &toml, bridge, &[("solo", h_solo)]);
    let mut walked = false;
    let entry = run_to_playing(&mut h, 600, &no_edit, &keep_all, |cmds| {
        walked |= navs_to(cmds, h_solo).next().is_some();
    })
    .expect("the solo scene must reach Playing");
    assert!(walked, "the solo actor must be relocated");
    assert!(
        entry.iter().any(
            |c| matches!(c, SceneCommand::CancelNavigation { actor } if *actor == h_solo)
        ),
        "entering Playing must cancel the solo actor's walk"
    );
}

/// Review defects 5 + 3: the partner is the player. A wall beside the pair (0.25 m from both
/// actors) made Stage 1 task the PLAYER to walk to an island, which 729b764 never did for this
/// geometry (its relocate threshold was 1.20 m). The player must never be tasked here; the
/// mover is staged beside the player where they stand and the scene starts.
#[test]
fn player_partner_is_never_tasked_to_walk_and_is_staged_where_they_stand() {
    let pack_id = "acme.stage1-player-partner";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::Wall,
        [0.40, -0.32, 1.0],
        [0.15, 0.60, 1.0],
    )]);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let targ_start = Vec3::new(0.0, -(stage_sep() + 0.05), 0.0);
    let h_player = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, true);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_player)],
    );
    let mut player_tasked = false;
    let entry = run_to_playing(&mut h, 900, &no_edit, &keep_all, |cmds| {
        player_tasked |= navs_to(cmds, h_player).next().is_some();
    })
    .expect("the scene must reach Playing");
    assert!(!player_tasked, "the player must never be tasked to walk");
    assert!(h.runner.drain_approach_failures().is_empty());
    let t = trace_align(&mut h, h_init, h_player, &entry, 90, &no_edit);
    assert_align(&t, "player partner");
}

/// Review defect 6: with a third role a relocate walked only the pair, so the align blend slid
/// the third actor by the whole relocate distance. Scenes with more than two roles are not
/// relocated (729b764 would not have for this 0.75 m island shift either).
#[test]
fn three_role_scene_is_not_relocated() {
    let pack_id = "acme.stage1-three-relocate";
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target", "third"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::Wall,
        [0.40, -0.32, 1.0],
        [0.15, 0.60, 1.0],
    )]);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let targ_start = Vec3::new(0.0, -(stage_sep() + 0.05), 0.0);
    let h_targ = bridge.spawn_actor(2, facing(targ_start, std::f32::consts::PI), skel, false);
    let h_third = bridge.spawn_actor(3, facing(Vec3::new(-1.2, -0.4, 0.0), 0.0), skel, false);
    let mut h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ), ("third", h_third)],
    );
    let mut tasked = false;
    let entry = run_to_playing(&mut h, 900, &no_edit, &keep_all, |cmds| {
        tasked |= cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::NavigateToAnchor { .. }));
    })
    .expect("the three-role scene must reach Playing");
    assert!(!tasked, "a three-role scene must not be relocated");
    assert!(h.runner.drain_approach_failures().is_empty());
    let t = trace_align(&mut h, h_init, h_targ, &entry, 90, &no_edit);
    assert_align(&t, "three roles");
}

/// Review defect 7: the relocate partner got a single `NavigateToAnchor`; when that task ended
/// early nothing re-issued it. It must be re-tasked to its slot on the repath throttle.
#[test]
fn relocate_partner_whose_task_ends_early_is_retasked() {
    let (mut h, h_init, h_targ) = boxed_in_pair("acme.stage1-relocate-retask");
    let mut partner_navs = 0usize;
    let mut dropped = false;
    let mut start_x = None;
    let mut entry = None;
    for _ in 0..(20.0 / DT) as u32 {
        let cmds = h.step(no_edit, keep_all);
        partner_navs += navs_to(&cmds, h_targ).count();
        if h.playing() {
            entry = Some(cmds);
            break;
        }
        assert!(h.runner.scene_phase(h.sid).is_some(), "the scene aborted");
        let px = h.snap_pos(h_targ).x;
        let sx = *start_x.get_or_insert(px);
        if !dropped && partner_navs > 0 && px - sx >= 0.10 {
            dropped = true;
            // The partner's walk task ends early (the game cleared it).
            h.execute(&[SceneCommand::CancelNavigation { actor: h_targ }]);
        }
    }
    assert!(dropped, "the partner must have started its relocate walk");
    let entry = entry.expect("the relocate must reach Stage 2");
    assert!(
        partner_navs >= 2,
        "the stopped partner must be re-tasked to its slot ({partner_navs} task(s))"
    );
    assert!(h.runner.drain_approach_failures().is_empty());
    assert!(
        h.snap_pos(h_targ).x >= 1.2,
        "the re-tasked partner must reach its slot: {:?}",
        h.snap_pos(h_targ)
    );
    let t = trace_align(&mut h, h_init, h_targ, &entry, 90, &no_edit);
    assert_align(&t, "re-tasked partner");
}

/// Pair 1.10 m apart (inside the 1.25 m capture radius, 0.375 m beyond the stage separation):
/// the mover is tasked a short walk it never takes.
fn refusing_mover(pack_id: &str, dist: f32) -> (Harness, EntityHandle, EntityHandle) {
    let toml = facing_pair_pack(pack_id, "", &["initiator", "target"]);
    let skel = SkeletonMetrics::preset_average();
    let mut bridge = MockBridge::new(DT);
    // Far away: only keeps the perception path populated.
    bridge.set_mock_obstacles(vec![MockObstacle::new(
        ObstacleKind::StaticWorld,
        [9.0, 9.0, 0.5],
        [0.2, 0.2, 0.5],
    )]);
    let h_init = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let h_targ = bridge.spawn_actor(
        2,
        facing(Vec3::new(0.0, -dist, 0.0), std::f32::consts::PI),
        skel,
        false,
    );
    let h = Harness::start(
        pack_id,
        &toml,
        bridge,
        &[("initiator", h_init), ("target", h_targ)],
    );
    (h, h_init, h_targ)
}

/// Review defect 8: `has_moved` came from the change in pair distance, so a partner drifting
/// 0.10 m armed the short (0.35 s) stall hand-off for a mover that never started walking. The
/// mover's own displacement decides: it gets the full no-start wait (0.75 s).
#[test]
fn drifting_partner_does_not_arm_the_stall_handoff_of_a_mover_that_never_started() {
    let (mut h, h_init, h_targ) = refusing_mover("acme.stage1-drift", 1.10);
    let drift = std::cell::Cell::new(0.0f32);
    let edit = |w: &mut WorldSnapshot| {
        if let Some(a) = w.actors.iter_mut().find(|a| a.handle == h_targ) {
            a.root.position[1] -= drift.get();
        }
    };
    let refuse = |c: &SceneCommand| {
        !matches!(c, SceneCommand::NavigateToAnchor { actor, .. } if *actor == h_init)
    };
    let mut entry = None;
    for i in 0..120u32 {
        // The partner shuffles 0.10 m back over ticks 4..=6 (pair distance 1.10 -> 1.20 m).
        drift.set((i.saturating_sub(3) as f32 * 0.0334).min(0.10));
        let cmds = h.step(edit, refuse);
        if h.playing() {
            entry = Some((i, cmds));
            break;
        }
    }
    let (i, entry) = entry.expect("the no-start hand-off must still reach Stage 2");
    let t_enter = (i + 1) as f32 * DT;
    assert!(
        t_enter >= 0.70,
        "a mover that never moved must get the 0.75 s no-start wait, entered after {t_enter:.2} s"
    );
    assert!(h.runner.drain_approach_failures().is_empty());
    let t = trace_align(&mut h, h_init, h_targ, &entry, 90, &edit);
    assert_align(&t, "drifting partner");
}

/// Review defect 9: a no-start / stall hand-off leaves the mover up to ~0.6 m from its slot and
/// the align blend covered it in the configured 0.5 s (peak glide ~2 m/s). The blend must last
/// long enough that the glide never exceeds the approach walk speed.
#[test]
fn handoff_residual_is_blended_no_faster_than_walking() {
    let (mut h, h_init, h_targ) = refusing_mover("acme.stage1-glide", 1.25);
    let refuse = |c: &SceneCommand| {
        !matches!(c, SceneCommand::NavigateToAnchor { actor, .. } if *actor == h_init)
    };
    let entry = run_to_playing(&mut h, 300, &no_edit, &refuse, |_| {})
        .expect("the no-start hand-off must reach Stage 2");
    assert!(h.runner.drain_approach_failures().is_empty());
    let t = trace_align(&mut h, h_init, h_targ, &entry, 120, &no_edit);
    assert_align(&t, "hand-off residual");
    assert!(
        xy(t.mover_final).distance(xy(t.mover_ref)) >= 0.45,
        "the hand-off must leave a large residual for this test to mean anything"
    );
    assert!(
        t.mover_max_speed_mps <= WALK_MPS * 1.03,
        "the align glide peaked at {:.2} m/s, faster than the {WALK_MPS} m/s approach walk",
        t.mover_max_speed_mps
    );
}
