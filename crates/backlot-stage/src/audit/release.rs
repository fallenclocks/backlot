//! Offline return to the standing rest pose during a terminal clip fade.
//! Capture the composed arm once. Re-solving a wrist against a simultaneously
//! fading underlay can switch the shortest rotation arc in the middle of a turn.
use crate::{
    grip_clearance::{ProbeGripKey, ENTRY_LATERAL_EXTENT_M},
    ik::EffectorAlignMode,
    manifest::{NodeSpec, PostureState},
    pose_eval::{ActorRigPose, PoseLayerStackInput, PoseOverrideLayer},
};
use backlot_bridge::{
    bones::{
        bone_parent_id, SKEL_L_FOREARM, SKEL_L_HAND, SKEL_L_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND,
        SKEL_R_UPPER_ARM,
    },
    BonePoseOverride,
};
use glam::Quat;
use std::collections::BTreeMap;

struct ReturnArm {
    remaining: f32,
    held: [Quat; 3],
}

#[derive(Default)]
struct Track {
    tick: u64,
    last_left: f32,
    weight: f32,
    held: bool,
    path: Option<ReturnArm>,
}

impl Track {
    // Require evidence of a seated grip before allowing a return. A fresh
    // effector or an increasing capture weight is not a release.
    fn observe(&mut self, tick: u64, left: f32, weight: f32, seated: bool) -> bool {
        let falling = self.tick + 1 == tick && left < self.last_left && weight < self.weight;
        if !falling {
            self.path = None;
            self.held = false;
        }
        let release = falling && self.held;
        self.held |= seated && weight >= 0.99;
        self.tick = tick;
        self.last_left = left;
        self.weight = weight;
        release
    }
}

/// Scoped to one simulated pair. A missing plan, changed socket, interrupted
/// node or non-decreasing fade may never reuse a previous return trajectory.
#[derive(Default)]
pub(super) struct Releases {
    tick: u64,
    arms: BTreeMap<(ProbeGripKey, u16), Track>,
}

impl Releases {
    pub(super) fn advance(&mut self, tick: u64) {
        self.arms.retain(|_, arm| arm.tick + 1 == tick);
        self.tick = tick;
    }

    // Once outside the opening's lateral extent there is no entry gap.
    // Continue an existing return only for the same active hand and sockets.
    pub(super) fn returning(&self, key: ProbeGripKey, hand: u16) -> bool {
        self.arms
            .get(&(key, hand))
            .is_some_and(|track| track.path.is_some())
    }

    pub(super) fn correction(
        &mut self,
        key: ProbeGripKey,
        hand: u16,
        node: &NodeSpec,
        elapsed: f32,
        input: &PoseLayerStackInput<'_>,
        pose: &ActorRigPose,
    ) -> Option<PoseOverrideLayer> {
        if node.looping || input.posture != PostureState::Standing || key.0 == key.1 {
            return None;
        }
        let mut clips = node.clips.iter().filter(|clip| clip.role == input.role);
        let clip = clips.next()?;
        let fade = clip.blend_out_sec;
        if clips.next().is_some()
            || clip.bclip_path.is_none()
            || !fade.is_finite()
            || fade <= 0.0
            || clip.blend_in_sec + fade > node.duration_sec
        {
            return None;
        }
        let left = (node.duration_sec - elapsed).max(0.0);
        if left > fade {
            return None;
        }
        let ids = match hand {
            SKEL_R_HAND => [SKEL_R_UPPER_ARM, SKEL_R_FOREARM, hand],
            SKEL_L_HAND => [SKEL_L_UPPER_ARM, SKEL_L_FOREARM, hand],
            _ => return None,
        };
        let mut hands = input.effectors.iter().filter(|e| e.source_bone_id == hand);
        let effector = hands.next()?;
        if hands.next().is_some()
            || effector.align_mode != EffectorAlignMode::AlignNormal
            || !effector.position_weight.is_finite()
            || effector.position_weight <= 0.0
            || input.additive_layers.iter().any(|l| {
                l.overrides
                    .iter()
                    .any(|o| ids.contains(&o.bone_id) && o.weight > 0.0)
            })
        {
            return None;
        }
        let writes = |layer: &PoseOverrideLayer, id: u16| {
            let mut entries = layer.overrides.iter().filter(|o| o.bone_id == id);
            entries.next().is_some_and(|o| {
                o.weight > 0.0
                    && o.weight.is_finite()
                    && o.local_rotation
                        .is_some_and(|q| Quat::from_array(q).is_normalized())
            }) && entries.next().is_none()
        };
        let layer = input.pre_expr_ik_layer?;
        if layer.additive || layer.weight <= 0.0 || !ids.iter().all(|id| writes(layer, *id)) {
            return None;
        }
        let rotation = |bone| {
            let q = pose
                .bones
                .iter()
                .find(|(id, _)| *id == bone)?
                .1
                .rotation_quat();
            q.is_normalized().then_some(q)
        };
        let root = input.root.rotation_quat();
        let raw = [rotation(ids[0])?, rotation(ids[1])?, rotation(ids[2])?];
        let miss = (pose
            .bones
            .iter()
            .find(|(id, _)| *id == hand)?
            .1
            .position_vec3()
            + raw[2] * effector.source_offset_local)
            .distance(effector.target_world);
        if !miss.is_finite() || !root.is_normalized() {
            return None;
        }
        let track = self.arms.entry((key, hand)).or_default();
        let seated = miss < ENTRY_LATERAL_EXTENT_M * 0.25;
        if !track.observe(self.tick, left, effector.position_weight, seated) {
            return None;
        }
        // Reserve the first quarter of the fade for the tracked grip. Allow
        // a well-seated hand a little longer. Start only while a single real
        // base clip contributes the arm and the target is in front.
        let fraction = left / fade;
        if track.path.is_none() {
            let towards = root.conjugate() * (effector.target_world - input.root.position_vec3());
            let has_base = input
                .base_layers
                .iter()
                .filter(|l| !l.additive && l.weight > 0.0 && writes(l, ids[0]) && writes(l, ids[1]))
                .count()
                == 1;
            if !(0.60..=0.75).contains(&fraction)
                || (fraction > 0.69 && seated)
                || !has_base
                || -towards.y <= towards.x.abs()
            {
                return None;
            }
            track.path = Some(ReturnArm {
                remaining: left,
                held: raw.map(|q| (root.conjugate() * q).normalize()),
            });
            return None;
        }
        let start = track.path.as_ref()?;
        let phase = (1.0 - left / start.remaining).clamp(0.0, 1.0);
        // Draw the elbow back before the forearm descends. The canonical
        // frame faces -Y. A small positive rotation around X moves the elbow
        // away from a front-facing recipient. All three bones finish at rest.
        // The shoulder leads. Give the distal chain less delay when the
        // hand needed more time on the target, keeping turn rates bounded.
        let slack = ((start.remaining / fade - 2.0 / 3.0) * 12.0).clamp(0.0, 1.0);
        let ramp = 0.10 + 0.04 * slack;
        let delay = 0.10 * slack;
        let upper = eased_phase(phase * 1.24, ramp);
        let distal = eased_phase((phase - delay) / (1.0 - delay), ramp);
        let back = 0.35 * (std::f32::consts::PI * upper).sin();
        let goals = [
            root * Quat::from_rotation_x(back) * start.held[0].slerp(Quat::IDENTITY, upper),
            root * start.held[1].slerp(Quat::IDENTITY, distal),
            root * start.held[2].slerp(Quat::IDENTITY, distal),
        ];
        // Apply local deltas to the ordinary stack, then run FK and the
        // existing audit on the result. Never modify the underlying weights.
        let mut parent = rotation(bone_parent_id(ids[0])?)?;
        let mut desired_parent = parent;
        let mut overrides = Vec::with_capacity(3);
        for i in 0..3 {
            let actual = parent.conjugate() * raw[i];
            let desired = desired_parent.conjugate() * goals[i];
            overrides.push(BonePoseOverride {
                bone_id: ids[i],
                weight: 1.0,
                local_rotation: Some((actual.conjugate() * desired).normalize().to_array()),
                local_translation: None,
                local_scale: None,
            });
            parent = raw[i];
            desired_parent = goals[i];
        }
        Some(PoseOverrideLayer {
            weight: 1.0,
            additive: true,
            overrides,
        })
    }
}

// Integral of a trapezoidal velocity profile. Keep the peak turn rate
// lower than a quintic ease while still starting and ending at rest.
fn eased_phase(t: f32, ramp: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let h = t.min(1.0 - t);
    let eased = if h < ramp {
        h * h / (2.0 * ramp)
    } else {
        h - 0.5 * ramp
    } / (1.0 - ramp);
    if t <= 0.5 {
        eased
    } else {
        1.0 - eased
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_continuous_falling_grip_can_withdraw() {
        let mut track = Track::default();
        assert!(!track.observe(10, 0.37, 0.94, true));
        assert!(!track.observe(11, 0.35, 0.91, true));
        assert!(!track.observe(12, 0.34, 1.0, true));
        assert!(track.observe(13, 0.33, 0.94, true));
        assert!(!track.observe(14, 0.32, 0.95, false));
        assert!(!track.observe(15, 0.31, 0.90, false));
        assert!(!track.observe(16, 0.30, 1.0, true));
        assert!(!track.observe(18, 0.28, 0.92, false));
        assert!(!track.observe(19, 0.27, 1.0, true));
        assert!(!track.observe(20, 0.28, 0.8, true));
    }
}
