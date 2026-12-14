//! Read-only ring for F4 previews. Cursor navigation never seeks the runner.
use super::*;
use backlot_bridge::pose_capture::ArmDiagnostic;
use backlot_stage::contact_diagnostics::{Goal, Measurement, Observation, Source};
use std::collections::VecDeque;

const LIMIT: usize = 512;
const CHANNELS: [&str; 4] = ["Initiator R", "Initiator L", "Target R", "Target L"];

#[derive(Debug, Clone, Copy)]
struct Frame {
    tick: u64,
    inactive: [bool; 4],
    hands: [Option<(ArmDiagnostic, Measurement)>; 4],
}

#[derive(Debug)]
pub(super) struct Inspector {
    scene: Option<SceneInstanceId>,
    frames: VecDeque<Frame>,
    cursor: Option<usize>,
    channel: usize,
}

impl Default for Inspector {
    fn default() -> Self {
        Self {
            scene: None,
            frames: VecDeque::with_capacity(LIMIT),
            cursor: None,
            channel: 0,
        }
    }
}

fn hand_observation(snapshot: &WorldSnapshot, actor: EntityHandle, bone: u16) -> Option<Observation> {
    let owner = snapshot.actors.iter().find(|a| a.handle == actor)?;
    if owner.flags.contains(ActorStateFlags::BONES_REFERENCE_FALLBACK) {
        return None;
    }
    let (_, frame) = snapshot.bones_for(owner).iter().find(|(id, _)| *id == bone)?;
    Some(Observation { actor, tick: snapshot.tick, frame: *frame })
}

impl<B: GameBridge> RuntimeHost<B> {
    pub(super) fn record_preview_contacts(&mut self, tick: u64) {
        let Some(id) = self.preview_instance() else {
            self.inspector.scene = None;
            return;
        };
        let Some(scene) = self.runner.active_scene(id) else {
            return;
        };
        let snapshot = &self.main_snapshot;
        let mut inactive = [false; 4];
        let hands = std::array::from_fn(|i| {
            let actor = *scene.role_bindings.get(["initiator", "target"][i / 2])?;
            let left = i % 2 == 1;
            let bone = if left { SKEL_L_HAND } else { SKEL_R_HAND };
            inactive[i] = self.runner.arm_requested(id, actor, tick, left) == Some(false);
            let arm = self.runner.arm_diagnostic(id, actor, tick, left)?;
            let obs = hand_observation(snapshot, actor, bone);
            let m = Goal {
                actor,
                tick,
                target_m: arm.target_world_m,
                offset_m: arm.source_offset_local_m,
                requested_gap_mm: 0.,
                weight: arm.position_weight,
                unreachable: arm.reach_excess_mm > 0.,
            }
            .measure(Source::PreCommandSnapshot, obs);
            Some((arm, m))
        });
        self.inspector.record(
            id,
            Frame {
                tick,
                hands,
                inactive,
            },
        );
    }
}

impl Inspector {
    fn record(&mut self, scene: SceneInstanceId, frame: Frame) {
        if self.scene != Some(scene) {
            self.frames.clear();
            self.scene = Some(scene);
            self.cursor = None;
            self.channel = 0;
        }
        // Freeze only the diagnostic window. Never pause game state.
        if self.cursor.is_some() {
            return;
        }
        if let Some(last) = self.frames.back() {
            if last.tick == frame.tick {
                return;
            }
            if last.tick > frame.tick {
                self.frames.clear();
            }
        }
        if self.frames.len() == LIMIT {
            self.frames.pop_front();
        }
        self.frames.push_back(frame);
    }

    pub(super) fn key(&mut self, vk: u32) -> bool {
        let Some(end) = self.frames.len().checked_sub(1) else {
            return false;
        };
        let current = self.cursor.unwrap_or(end);
        match vk {
            0x09 => self.channel = (self.channel + 1) % 4,
            0x21 => self.cursor = Some(current.saturating_sub(1)),
            0x22 => self.cursor = Some((current + 1).min(end)),
            0x24 => {
                self.cursor = self
                    .frames
                    .iter()
                    .enumerate()
                    .filter_map(|(i, f)| Some((i, f.hands[self.channel]?.1.error_mm?)))
                    .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
                    .map(|x| x.0)
                    .or(Some(current));
            }
            0x23 => {
                self.cursor = None;
                if self.scene.is_none() {
                    self.frames.clear();
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn lines(&self) -> Option<[String; 5]> {
        let end = self.frames.len().checked_sub(1)?;
        let index = self.cursor.unwrap_or(end);
        let selected = &self.frames[index];
        let mode = if self.cursor.is_some() || self.scene.is_none() {
            "Record"
        } else {
            "Live"
        };
        let title = format!(
            "{mode}  {}  t{}  pre-command snapshot",
            CHANNELS[self.channel], selected.tick
        );
        let (gap, clamp) = match selected.hands[self.channel] {
            Some((a, m)) => {
                let fmt =
                    |v: Option<f32>| v.map(|v| format!("{v:.1}")).unwrap_or_else(|| "--".into());
                (
                    format!(
                        "{:?}  goal {:.1}  gap {}  error {} mm",
                        m.state,
                        m.requested_gap_mm,
                        fmt(m.observed_gap_mm),
                        fmt(m.error_mm)
                    ),
                    format!(
                        "IK {:.1} mm  reach +{:.1} mm  twist +{:.1}  swing +{:.1} deg",
                        a.residual_mm(),
                        a.reach_excess_mm,
                        a.twist_excess_deg,
                        a.swing_excess_deg
                    ),
                )
            }
            None if selected.inactive[self.channel] => {
                ("Inactive".into(), "No positional goal".into())
            }
            None => ("Missing arm solve".into(), "No observation".into()),
        };
        // Each symbol summarizes a window, retaining gaps even when downsampled.
        let mut strip = String::with_capacity(44);
        let step = self.frames.len().div_ceil(40);
        for start in (0..=end).step_by(step) {
            let stop = (start + step).min(end + 1);
            let weight =
                |i: usize| self.frames[i].hands[self.channel].map_or(0., |a| a.0.position_weight);
            let prev = if start == 0 { 0. } else { weight(start - 1) };
            let next = weight(stop - 1);
            let mark = if (start.max(1)..stop)
                .any(|j| self.frames[j - 1].tick.checked_add(1) != Some(self.frames[j].tick))
            {
                '?'
            } else if next > prev + 1e-4 {
                '+'
            } else if next < prev - 1e-4 {
                '-'
            } else if next > 0. {
                '='
            } else {
                '.'
            };
            if (start..stop).contains(&index) {
                strip.push('[');
                strip.push(mark);
                strip.push(']');
            } else {
                strip.push(mark);
            }
        }
        Some([
            title,
            gap,
            clamp,
            format!("Weight {strip}"),
            "Tab hand   PgUp/Dn step   Home worst   End resume".into(),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_stage::contact_diagnostics::State;
    fn sample(tick: u64, error: f32) -> Frame {
        let a = ArmDiagnostic {
            position_weight: 1.,
            reach_excess_mm: 0.,
            target_world_m: [0.; 3],
            solved_world_m: [0.; 3],
            source_offset_local_m: [0.; 3],
            twist_excess_deg: 0.,
            swing_excess_deg: 0.,
            elbow_twist_deg: 0.,
        };
        let m = Measurement {
            source: Source::PreCommandSnapshot,
            state: State::Measured,
            requested_gap_mm: 0.,
            observed_gap_mm: Some(error),
            error_mm: Some(error),
        };
        Frame {
            tick,
            inactive: [false, false, true, true],
            hands: [Some((a, m)), None, None, None],
        }
    }
    #[test]
    fn hand_observation_excludes_reference_fallback_and_recovers_on_live_sample() {
        let mut bridge = backlot_bridge::MockBridge::default();
        let actor = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut snapshot = WorldSnapshot::with_capacity(1, 64, 0, 0);
        bridge.capture_snapshot(7, &mut snapshot);
        let hand = hand_observation(&snapshot, actor, SKEL_R_HAND).unwrap();
        assert_eq!(hand.actor, actor);
        assert_eq!(hand.tick, 7);
        snapshot.actors[0].flags.insert(ActorStateFlags::BONES_REFERENCE_FALLBACK);
        assert!(hand_observation(&snapshot, actor, SKEL_R_HAND).is_none());
        snapshot.actors[0].flags.remove(ActorStateFlags::BONES_REFERENCE_FALLBACK);
        snapshot.actors[0].flags.insert(ActorStateFlags::BONES_LIVE_WORLD_SPACE);
        let live = hand_observation(&snapshot, actor, SKEL_R_HAND).unwrap();
        assert_eq!(live.frame, hand.frame);
    }

    #[test]
    fn recording_is_bounded_and_navigation_never_changes_input() {
        let mut i = Inspector::default();
        assert!(!i.key(0x24));
        for t in 0..=LIMIT as u64 {
            i.record(4, sample(t, if t == 5 { 77. } else { 0. }));
        }
        assert_eq!(i.frames.len(), LIMIT);
        assert!(i.key(0x24));
        assert!(i.lines().unwrap()[0].contains("t5 "));
        i.record(4, sample(900, 999.));
        assert_eq!(i.frames.back().unwrap().tick, LIMIT as u64);
        assert!(i.key(0x21));
        assert_eq!(i.cursor, Some(3));
        assert!(i.key(0x22));
        assert_eq!(i.cursor, Some(4));
        assert!(i.key(0x09));
        assert!(i.lines().unwrap()[1].contains("Missing"));
        assert!(i.key(0x09));
        assert_eq!(i.lines().unwrap()[1], "Inactive");
        i.record(5, sample(1, 1.));
        assert_eq!(i.frames.len(), 1);
        assert_eq!(i.cursor, None);
        i.record(5, sample(3, 2.));
        assert!(i.lines().unwrap()[3].contains('?'));
        i.scene = None;
        assert!(i.key(0x23));
        assert!(i.lines().is_none());
    }
}
