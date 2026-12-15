//! Optional checks on the actual paired playback, after all FK refinements.
use super::*;
use backlot_bridge::bones::{bone_name_to_id, bone_parent_id};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    schema_version: u32,
    pack_id: String,
    scene_id: String,
    #[serde(default)]
    rotation: Vec<Rotation>,
    #[serde(default)]
    plant: Vec<Plant>,
    #[serde(default)]
    contact: Vec<Contact>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rotation {
    id: String,
    role: String,
    bone: String,
    at_sec: f32,
    degrees_xyz: [f32; 3],
    tolerance_deg: f32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plant {
    id: String,
    role: String,
    bone: String,
    from_sec: f32,
    to_sec: f32,
    max_drift_mm: f32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Contact {
    id: String,
    role: String,
    bone: String,
    other_role: String,
    other_bone: String,
    from_sec: f32,
    to_sec: f32,
    max_gap_mm: f32,
    #[serde(default)]
    offset_m: [f32; 3],
    #[serde(default)]
    other_offset_m: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
struct Target {
    role: String,
    bone: u16,
}
#[derive(Clone, Debug, PartialEq)]
enum Metric {
    Rotation(Quat, [f32; 3]),
    Plant,
    Contact(Target, Vec3, Vec3),
}
#[derive(Clone, Debug, PartialEq)]
struct Spec {
    id: String,
    target: Target,
    start: f32,
    end: f32,
    limit: f32,
    metric: Metric,
}
#[derive(Clone, Debug, PartialEq)]
pub struct MotionExpectations {
    pack: String,
    scene: String,
    duration: f32,
    specs: Vec<Spec>,
}

impl MotionExpectations {
    pub fn parse(text: &str, packs: &[PackManifest], lib: &BclipLibrary) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
        let count = file.rotation.len() + file.plant.len() + file.contact.len();
        if file.schema_version != 1 || !(1..=256).contains(&count) {
            return Err("expected schema_version = 1 and 1–256 motion checks".into());
        }
        let mut scenes = packs
            .iter()
            .flat_map(|p| p.scenes.iter().map(move |s| (&p.pack.id, s)));
        let Some((pack, scene)) = scenes.next() else {
            return Err("no selected scene".into());
        };
        if scenes.next().is_some()
            || *pack != file.pack_id
            || scene.id != file.scene_id
            || !(if scene.shared_origin() {
                scene.valid_shared_origin_pair()
            } else {
                scene.approach.pair_align_facing
                    && scene.roles.len() == 2
                    && scene.roles.iter().all(|r| r.required)
                    && scene.edges.is_empty()
                    && matches!(scene.nodes.as_slice(), [n] if n.id == scene.entry_node
                        && n.clips.len() == 2 && n.duration_sec.is_finite() && n.duration_sec > 0.
                        && n.clips[0].rate.is_finite() && n.clips[0].rate > 0.
                        && n.clips[0].rate == n.clips[1].rate)
            })
        {
            return Err(format!(
                "expected one single-node pair matching {}:{} with non-looping shared_origin or pair_align_facing = true",
                file.pack_id, file.scene_id
            ));
        }
        let node = &scene.nodes[0];
        let mut channels = BTreeMap::new();
        let mut duration = None;
        for role in &scene.roles {
            let mut matches = node.clips.iter().filter(|c| c.role == role.slot);
            let clip = matches
                .next()
                .and_then(|c| c.bclip_path.as_deref())
                .and_then(|p| lib.get_for_pack(Some(pack), p))
                .ok_or_else(|| format!("missing clip for {}", role.slot))?;
            let d = clip.duration_sec();
            if matches.next().is_some()
                || channels.insert(role.slot.as_str(), clip).is_some()
                || !d.is_finite()
                || d <= 0.
                || duration.is_some_and(|v| v != d)
                || clip.header.flags.contains(BclipFlags::LOOPING) != node.looping
                || (!scene.shared_origin()
                    && (node.duration_sec * node.clips[0].rate - d).abs() > 1e-5)
            {
                return Err(format!(
                    "ambiguous clip or mismatched duration/looping for {}",
                    role.slot
                ));
            }
            duration = Some(d);
        }
        let duration = duration.unwrap();
        let target = |role: String, name: String| -> Result<Target, String> {
            if !channels.contains_key(role.as_str()) {
                return Err(format!("unknown role {role}"));
            }
            let bone =
                bone_name_to_id(&name).ok_or_else(|| format!("unknown canonical bone {name}"))?;
            Ok(Target { role, bone })
        };
        let mut specs = Vec::new();
        for r in file.rotation {
            if r.at_sec == 0.0 {
                return Err(format!("{}: at_sec = 0 has no weighted playback sample during pair alignment. Choose a positive rotation time within half a tick of a weighted sample.", r.id));
            }
            let t = target(r.role, r.bone.clone())?;
            let mut tracks = channels[t.role.as_str()]
                .tracks
                .iter()
                .filter(|tr| tr.bone_id == t.bone);
            if tracks
                .next()
                .and_then(|tr| tr.rotations.as_ref())
                .is_none_or(Vec::is_empty)
                || tracks.next().is_some()
                || bone_parent_id(t.bone).is_none()
            {
                return Err(format!(
                    "{}: expected one authored local rotation channel for {} {}",
                    r.id, t.role, r.bone
                ));
            }
            let [x, y, z] = r.degrees_xyz.map(f32::to_radians);
            if !Vec3::new(x, y, z).is_finite() || r.tolerance_deg > 180. {
                return Err(format!("{}: invalid degrees or tolerance", r.id));
            }
            specs.push(Spec {
                id: r.id,
                target: t,
                start: r.at_sec,
                end: r.at_sec,
                limit: r.tolerance_deg,
                metric: Metric::Rotation(Quat::from_euler(EulerRot::XYZ, x, y, z), r.degrees_xyz),
            });
        }
        for p in file.plant {
            specs.push(Spec {
                id: p.id,
                target: target(p.role, p.bone)?,
                start: p.from_sec,
                end: p.to_sec,
                limit: p.max_drift_mm,
                metric: Metric::Plant,
            });
        }
        for c in file.contact {
            let a = Vec3::from_array(c.offset_m);
            let b = Vec3::from_array(c.other_offset_m);
            if c.role == c.other_role || !a.is_finite() || !b.is_finite() {
                return Err(format!(
                    "{}: contact requires distinct roles and finite offsets",
                    c.id
                ));
            }
            specs.push(Spec {
                id: c.id,
                target: target(c.role, c.bone)?,
                start: c.from_sec,
                end: c.to_sec,
                limit: c.max_gap_mm,
                metric: Metric::Contact(target(c.other_role, c.other_bone)?, a, b),
            });
        }
        let mut ids = std::collections::BTreeSet::new();
        for s in &specs {
            if !scene.shared_origin()
                && (!(0.0..duration).contains(&s.start) || !(0.0..duration).contains(&s.end))
            {
                return Err(format!("{}: expected times in the first playback period [0, {duration}) seconds, excluding the endpoint", s.id));
            }
            if s.id.trim().is_empty()
                || !ids.insert(&s.id)
                || !s.limit.is_finite()
                || s.limit < 0.
                || !(0.0..=duration).contains(&s.start)
                || !(s.start..=duration).contains(&s.end)
                || (s.start == s.end && !matches!(s.metric, Metric::Rotation(..)))
            {
                return Err(format!(
                    "{}: empty/duplicate id, invalid threshold or time outside 0..{duration} s",
                    s.id
                ));
            }
        }
        Ok(Self {
            pack: file.pack_id,
            scene: file.scene_id,
            duration,
            specs,
        })
    }

    pub(super) fn start(&self, pack: &str, scene: &str) -> Checks<'_> {
        Checks {
            duration: self.duration,
            previous: 0.,
            invalid: self.pack != pack || self.scene != scene,
            states: self.specs.iter().map(State::new).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionExcess {
    pub at_sec: f32,
    pub tick: TickId,
    pub measured: f32,
    pub witness_m: [[f32; 3]; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionCheck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_sec: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over_limit_samples: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_excess: Option<MotionExcess>,
    pub id: String,
    pub kind: String,
    pub role: String,
    pub bone: String,
    pub other_role: Option<String>,
    pub other_bone: Option<String>,
    pub degrees_xyz: Option<[f32; 3]>,
    pub witness_m: Option<[[f32; 3]; 2]>,
    pub passed: bool,
    pub measured: Option<f32>,
    pub threshold: f32,
    pub unit: String,
    pub at_sec: Option<f32>,
    pub tick: Option<TickId>,
    pub sample_count: u64,
    pub issue: Option<String>,
}
pub(super) struct Checks<'a> {
    duration: f32,
    previous: f32,
    pub(super) invalid: bool,
    states: Vec<State<'a>>,
}
struct State<'a> {
    spec: &'a Spec,
    result: MotionCheck,
    origin: Option<Vec3>,
    covered_start: bool,
    covered_end: bool,
}
impl Target {
    fn transform(&self, poses: &[ActorRigPose], id: u16) -> Option<(Vec3, Quat)> {
        let pose = poses.iter().find(|p| p.role == self.role)?;
        let tf = &pose.bones.iter().find(|(b, _)| *b == id)?.1;
        let p = Vec3::from_array(tf.position);
        let q = Quat::from_array(tf.rotation);
        (p.is_finite() && q.is_normalized()).then(|| (p, q.normalize()))
    }
}
impl<'a> State<'a> {
    fn new(spec: &'a Spec) -> Self {
        let name = |t: &Target| {
            backlot_bridge::bones::bone_id_to_name(t.bone)
                .expect("validated canonical motion bone")
                .to_owned()
        };
        let (kind, unit, other, degrees_xyz) = match &spec.metric {
            Metric::Rotation(_, degrees) => ("rotation", "deg", None, Some(*degrees)),
            Metric::Plant => ("plant", "mm", None, None),
            Metric::Contact(t, ..) => ("contact", "mm", Some(t), None),
        };
        Self {
            spec,
            origin: None,
            covered_start: false,
            covered_end: false,
            result: MotionCheck {
                window_sec: degrees_xyz.is_none().then_some([spec.start, spec.end]),
                over_limit_samples: None,
                first_excess: None,
                id: spec.id.clone(),
                kind: kind.into(),
                role: spec.target.role.clone(),
                bone: name(&spec.target),
                other_role: other.map(|t| t.role.clone()),
                other_bone: other.map(name),
                degrees_xyz,
                witness_m: None,
                passed: false,
                measured: None,
                threshold: spec.limit,
                unit: unit.into(),
                at_sec: None,
                tick: None,
                sample_count: 0,
                issue: None,
            },
        }
    }
    fn measure(&mut self, poses: &[ActorRigPose]) -> Option<(f32, Option<[Vec3; 2]>)> {
        let t = &self.spec.target;
        let (p, q) = t.transform(poses, t.bone)?;
        let points = match &self.spec.metric {
            Metric::Plant => [self.origin.get_or_insert(p).truncate().extend(p.z), p],
            Metric::Contact(other, a, b) => {
                let (op, oq) = other.transform(poses, other.bone)?;
                [p + q * *a, op + oq * *b]
            }
            Metric::Rotation(want, _) => {
                let (_, parent) = t.transform(poses, bone_parent_id(t.bone)?)?;
                let error = want.conjugate() * parent.conjugate() * q;
                return Some((
                    (2. * error.xyz().length().atan2(error.w.abs())).to_degrees(),
                    None,
                ));
            }
        };
        Some((points[0].distance(points[1]) * 1000., Some(points)))
    }
    fn record(
        &mut self,
        tick: TickId,
        time: f32,
        step: f32,
        duration: f32,
        poses: &[ActorRigPose],
    ) {
        let s = self.spec;
        let rot = matches!(s.metric, Metric::Rotation(..));
        let half = step * 0.5 + 1e-5;
        if rot {
            if (time - s.start).abs() > half
                || (s.start == duration && time != duration)
                || self
                    .result
                    .at_sec
                    .is_some_and(|old| (old - s.start).abs() <= (time - s.start).abs())
            {
                return;
            }
        } else if time < s.start - 1e-5 || time > s.end + 1e-5 {
            return;
        }
        self.covered_start |= time - s.start <= step + 1e-5;
        self.covered_end |= s.end - time <= step + 1e-5 && (s.end != duration || time == duration);
        let Some((value, points)) = self.measure(poses).filter(|(x, _)| x.is_finite()) else {
            self.result.issue = Some(format!(
                "{}: missing or invalid FK transform at tick {tick}",
                s.id
            ));
            return;
        };
        let r = &mut self.result;
        let witness = points.map(|pair| pair.map(|v| v.to_array()));
        if rot {
            r.sample_count = 1
        } else {
            r.sample_count += 1;
            let count = r.over_limit_samples.get_or_insert(0);
            if value > s.limit {
                *count += 1;
                r.first_excess.get_or_insert_with(|| MotionExcess {
                    at_sec: time,
                    tick,
                    measured: value,
                    witness_m: witness.expect("plant and contact measurements have endpoints"),
                });
            }
        }
        if rot || r.measured.is_none_or(|m| value > m) {
            r.measured = Some(value);
            r.witness_m = witness;
            r.tick = Some(tick);
            r.at_sec = Some(time);
        }
    }
}
impl Checks<'_> {
    // Even a neutral rotation must be backed by a current weighted channel.
    pub(super) fn verify_layer(
        &mut self,
        tick: TickId,
        role: &str,
        overrides: &[backlot_bridge::BonePoseOverride],
    ) {
        for state in &mut self.states {
            let spec = state.spec;
            if spec.target.role != role
                || !matches!(spec.metric, Metric::Rotation(..))
                || state.result.issue.is_some()
            {
                continue;
            }
            let mut matching = overrides.iter().filter(|o| o.bone_id == spec.target.bone);
            let valid = matching.next().is_some_and(|o| {
                o.weight.is_finite()
                    && o.weight > 0.0
                    && o.local_rotation
                        .is_some_and(|q| Quat::from_array(q).is_normalized())
            });
            if !valid || matching.next().is_some() {
                state.result.issue = Some(format!(
                    "{}: missing, ambiguous or invalid rotation for {role} bone {} at tick {tick}",
                    spec.id, spec.target.bone
                ));
            }
        }
    }

    pub(super) fn references_tick(&self, tick: TickId) -> bool {
        self.states.iter().any(|s| {
            s.result.tick == Some(tick)
                || s.result
                    .first_excess
                    .as_ref()
                    .is_some_and(|sample| sample.tick == tick)
        })
    }

    pub(super) fn observe(&mut self, tick: TickId, time: f32, step: f32, poses: &[ActorRigPose]) {
        let expected = (self.previous + step).min(self.duration);
        self.invalid |=
            !time.is_finite() || time <= self.previous || (time - expected).abs() > 0.00051;
        self.previous = time;
        for s in &mut self.states {
            s.record(tick, time, step, self.duration, poses)
        }
    }
    pub(super) fn finish(self, playback: &SharedPlayback) -> Vec<MotionCheck> {
        let incomplete = self.invalid
            || playback.first_gap.is_some()
            || !playback.completed
            || (!playback.half_open && self.previous != self.duration);
        self.states.into_iter().map(|s| {
            let mut r = s.result;
            if incomplete || !s.covered_start || !s.covered_end
                || (r.kind != "rotation" && r.sample_count < 2) {
                r.issue.get_or_insert_with(|| format!(
                    "{}: missing or incomplete paired samples for {}..{} s (require playback through {} s)",
                    r.id, s.spec.start, s.spec.end, self.duration
                ));
            } else if let Some(m) = r.measured.filter(|v| *v > r.threshold) {
                r.issue.get_or_insert_with(|| format!(
                    "{} {}: {m:.4} {} exceeds {} {} at {:.5} s",
                    r.kind, r.id, r.unit, r.threshold, r.unit, r.at_sec.unwrap()
                ));
            }
            r.passed = r.issue.is_none();
            r
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pose(role: &str, p: Vec3, q: Quat) -> ActorRigPose {
        ActorRigPose {
            role: role.into(),
            actor: EntityHandle::INVALID,
            root: TransformPod::IDENTITY,
            posture: PostureState::Standing,
            bones: vec![(SKEL_L_FOOT, TransformPod::from_glam(p, q))],
            ik_pins_applied: vec![],
            pelvis_offset_m: [0.; 3],
        }
    }
    fn target(role: &str) -> Target {
        Target {
            role: role.into(),
            bone: SKEL_L_FOOT,
        }
    }
    #[test]
    fn motion_expect_slow_slide_and_return_keeps_peak_horizontal_excursion() {
        let spec = Spec {
            id: "plant".into(),
            target: target("a"),
            start: 0.,
            end: 2.,
            limit: 50.,
            metric: Metric::Plant,
        };
        let mut state = State::new(&spec);
        for i in 1..=201 {
            let x = (100 - (101 - i as i32).abs()) as f32 / 1000.;
            let p = Vec3::new(x, 0., x * 2.);
            state.record(
                i,
                (i - 1) as f32 / 100.,
                0.01,
                2.,
                &[pose("a", p, Quat::IDENTITY)],
            );
        }
        assert_eq!(state.result.window_sec, Some([0., 2.]));
        assert_eq!(state.result.over_limit_samples, Some(99));
        let first = state.result.first_excess.unwrap();
        assert_eq!(first.tick, 52);
        assert_eq!(first.at_sec, 0.51);
        assert_eq!(first.measured, 51.);
        assert_eq!(first.witness_m, [[0., 0., 0.102], [0.051, 0., 0.102]]);
        assert_eq!(state.result.tick, Some(101));
        assert_eq!(state.result.measured, Some(100.));
        assert_eq!(
            state.result.witness_m,
            Some([[0., 0., 0.2], [0.1, 0., 0.2]])
        );
    }
    #[test]
    fn motion_expect_local_points_move_together_and_partial_samples_fail() {
        let spec = Spec {
            id: "meet".into(),
            target: target("a"),
            start: 0.,
            end: 0.3,
            limit: 0.01,
            metric: Metric::Contact(target("b"), Vec3::X, Vec3::NEG_Y),
        };
        let expect = MotionExpectations {
            pack: "p".into(),
            scene: "s".into(),
            duration: 0.3,
            specs: vec![spec],
        };
        let playback = SharedPlayback {
            completed: true,
            ..Default::default()
        };
        for skip in [None, Some(1), Some(2), Some(3)] {
            let mut checks = expect.start("p", "s");
            for i in 1..=3 {
                if Some(i) == skip {
                    continue;
                }
                let p = Vec3::X * i as f32;
                checks.observe(
                    i,
                    i as f32 / 10.,
                    0.1,
                    &[
                        pose("a", p, Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)),
                        pose("b", p + 2. * Vec3::Y, Quat::IDENTITY),
                    ],
                );
            }
            let report = checks.finish(&playback);
            assert_eq!(report[0].passed, skip.is_none(), "{report:?}");
            assert_eq!(report[0].over_limit_samples, Some(0));
            assert_eq!(report[0].first_excess, None);
            let [a, b] = report[0].witness_m.unwrap().map(Vec3::from_array);
            assert_eq!(report[0].measured, Some(a.distance(b) * 1000.));
            assert_eq!(report[0].other_role.as_deref(), Some("b"));
        }
    }

    #[test]
    fn motion_expect_disjoint_contact_excesses_retain_first_and_peak() {
        let expect = MotionExpectations {
            pack: "p".into(),
            scene: "s".into(),
            duration: 0.5,
            specs: vec![Spec {
                id: "meet".into(),
                target: target("a"),
                start: 0.,
                end: 0.5,
                limit: 10.,
                metric: Metric::Contact(target("b"), Vec3::ZERO, Vec3::ZERO),
            }],
        };
        for missing in [None, Some(1), Some(5)] {
            let mut checks = expect.start("p", "s");
            for (index, gap) in [0., 0.02, 0.01, 0.04, 0.].into_iter().enumerate() {
                let tick = index as u64 + 1;
                let poses = [
                    pose("a", Vec3::ZERO, Quat::IDENTITY),
                    pose("b", Vec3::X * gap, Quat::IDENTITY),
                ];
                checks.observe(
                    tick,
                    tick as f32 / 10.,
                    0.1,
                    if missing == Some(tick) { &[] } else { &poses },
                );
            }
            assert!(checks.references_tick(2) && checks.references_tick(4));
            assert!(!checks.references_tick(3));
            let report = checks.finish(&SharedPlayback {
                completed: true,
                ..Default::default()
            });
            let r = &report[0];
            assert!(!r.passed);
            assert_eq!(r.sample_count, if missing.is_some() { 4 } else { 5 });
            assert_eq!(r.over_limit_samples, Some(2));
            assert_eq!(r.first_excess.as_ref().unwrap().measured, 20.);
            assert_eq!(r.measured, Some(40.));
            assert_eq!(
                r.issue.as_ref().unwrap().contains("missing"),
                missing.is_some()
            );
        }
    }

    #[test]
    fn motion_expect_neutral_requires_fresh_authored_rotation() {
        let spec = Spec {
            id: "neutral".into(),
            target: target("a"),
            start: 0.1,
            end: 0.1,
            limit: 0.01,
            metric: Metric::Rotation(Quat::IDENTITY, [0.; 3]),
        };
        let expect = MotionExpectations {
            pack: "p".into(),
            scene: "s".into(),
            duration: 0.2,
            specs: vec![spec],
        };
        for rotation in [None, Some(Quat::IDENTITY.to_array())] {
            let mut checks = expect.start("p", "s");
            checks.verify_layer(
                1,
                "a",
                &[backlot_bridge::BonePoseOverride::new(
                    SKEL_L_FOOT,
                    None,
                    rotation,
                    1.,
                )],
            );
            let mut actor = pose("a", Vec3::ZERO, Quat::from_rotation_z(1.));
            actor.bones.push((SKEL_L_CALF, actor.bones[0].1));
            checks.observe(1, 0.1, 0.1, &[actor]);
            assert!(checks.references_tick(1));
            assert_eq!(checks.states[0].result.issue.is_none(), rotation.is_some());
        }
    }
}
