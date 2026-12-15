//! Point-contact diagnostics in world metres. Reporting is independent of acceptance budgets.
use backlot_bridge::{pose_capture::ArmDiagnostic, EntityHandle, TickId, TransformPod};
use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    OfflineFk,
    PreCommandSnapshot,
    PostCommandPose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Inactive,
    Missing,
    Stale,
    Invalid,
    Unreachable,
    Measured,
}

/// A sample is admissible only for the requested owner, generation and tick.
/// Upstream code selects a bone or prop transform for the requested contact.
#[derive(Clone, Copy, Debug)]
pub struct Observation {
    pub actor: EntityHandle,
    pub tick: TickId,
    pub frame: TransformPod,
}

#[derive(Clone, Copy, Debug)]
pub struct Goal {
    pub actor: EntityHandle,
    pub tick: TickId,
    pub target_m: [f32; 3],
    pub offset_m: [f32; 3],
    pub requested_gap_mm: f32,
    pub weight: f32,
    /// Use explicit solver infeasibility only. A large error alone is not proof.
    pub unreachable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measurement {
    pub source: Source,
    pub state: State,
    pub requested_gap_mm: f32,
    pub observed_gap_mm: Option<f32>,
    pub error_mm: Option<f32>,
}

impl Goal {
    pub fn measure(&self, source: Source, observation: Option<Observation>) -> Measurement {
        let mut out = Measurement {
            source,
            state: State::Invalid,
            requested_gap_mm: self.requested_gap_mm,
            observed_gap_mm: None,
            error_mm: None,
        };
        if !self.actor.is_valid()
            || self.actor.gen == 0
            || !self.requested_gap_mm.is_finite()
            || self.requested_gap_mm < 0.0
            || !(0.0..=1.0).contains(&self.weight)
            || !Vec3::from_array(self.target_m).is_finite()
            || !Vec3::from_array(self.offset_m).is_finite()
        {
            return out;
        }
        if self.weight == 0.0 {
            out.state = State::Inactive;
            return out;
        }
        let Some(obs) = observation else {
            out.state = State::Missing;
            return out;
        };
        if obs.tick != self.tick || obs.actor != self.actor {
            out.state = State::Stale;
            return out;
        }
        // TransformPod::rotation_quat sanitizes malformed input for playback.
        let q = glam::Quat::from_array(obs.frame.rotation);
        if !q.is_finite() || !q.is_normalized() {
            return out;
        }
        let point = obs.frame.position_vec3() + q * Vec3::from_array(self.offset_m);
        let gap = point.distance(Vec3::from_array(self.target_m)) * 1000.0;
        if !gap.is_finite() {
            return out;
        }
        out.state = if self.unreachable {
            State::Unreachable
        } else {
            State::Measured
        };
        out.observed_gap_mm = Some(gap);
        out.error_mm = Some((gap - self.requested_gap_mm).abs());
        out
    }
}

/// One final command channel in an offline reconstruction. A pin and an
/// effector can share a bone. Never attach one solve to both requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Pin,
    Effector,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContactRow {
    pub tick: TickId,
    pub node: String,
    pub role: String,
    pub actor: EntityHandle,
    pub channel: Channel,
    pub bone: u16,
    pub weight: f32,
    pub target_world_m: [f32; 3],
    pub source_offset_local_m: [f32; 3],
    pub measurement: Measurement,
    pub solver: Option<ArmDiagnostic>,
}

/// Supports are recorded even for clips without any hand constraints.
/// Layer weights are optional so an absent leg layer stays distinguishable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SupportRow {
    pub tick: TickId,
    pub role: String,
    pub node: String,
    pub pelvis_offset_m: [f32; 3],
    pub base_weights: Vec<f32>,
    pub underlay_feet_m: [Option<[f32; 3]>; 2],
    pub leg_weights: [Option<f32>; 2],
    pub composed_feet_m: [Option<[f32; 3]>; 2],
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trace {
    pub fps: u32,
    pub contacts: Vec<ContactRow>,
    pub supports: Vec<SupportRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entry_stages: Vec<EntryStage>,
}

/// Controlled variants for offline shared-origin audits only.
#[cfg(any(test, feature = "mock"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryAblation {
    Off,
    Advance,
    Uniform,
}

/// Signed proxy gaps at the same world roots and layer weights as the audit.
/// Rows are left forearm, left hand, right forearm, right hand. Columns
/// are partner pelvis, belly, chest. Negative distances indicate overlap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntryStage {
    pub tick: TickId,
    pub stage: String,
    pub role: String,
    pub radii_mm: [f32; 4],
    pub torso_radii_mm: [[f32; 3]; 3],
    pub gaps_mm: [[f32; 3]; 4],
}

#[cfg(any(test, feature = "mock"))]
#[derive(Debug, Default)]
pub(crate) struct EntryProbe {
    pub ablation: Option<EntryAblation>,
    pub capture: bool,
    pub clip_hashes: std::collections::BTreeMap<EntityHandle, u64>,
    pub layers: std::collections::BTreeMap<EntityHandle, [Vec<backlot_bridge::BonePoseOverride>; 6]>,
}
impl Trace {
    pub fn worst(&self) -> Option<&ContactRow> {
        self.contacts
            .iter()
            .filter(|x| x.measurement.error_mm.is_some())
            .max_by(|a, b| {
                a.measurement
                    .error_mm
                    .unwrap()
                    .total_cmp(&b.measurement.error_mm.unwrap())
                    .then_with(|| b.tick.cmp(&a.tick))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;
    #[test]
    fn transformed_grasp_reports_gap_and_rejects_stale_or_missing_inputs() {
        let actor = EntityHandle::new(6, 1);
        let mut goal = Goal {
            actor,
            tick: 9,
            target_m: [1.0, 0.12, 0.0],
            offset_m: [0.1, 0.0, 0.0],
            requested_gap_mm: 5.0,
            weight: 1.0,
            unreachable: false,
        };
        let mut obs = Observation {
            actor,
            tick: 9,
            frame: TransformPod::from_glam(
                Vec3::X,
                Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            ),
        };
        let read = |g: &Goal, o: Observation| g.measure(Source::PostCommandPose, Some(o));
        let m = read(&goal, obs);
        assert!((m.error_mm.unwrap() - 15.0).abs() < 0.001);
        assert_eq!(goal.measure(Source::OfflineFk, None).state, State::Missing);
        goal.unreachable = true;
        assert_eq!(read(&goal, obs).state, State::Unreachable);
        obs.tick = 8;
        assert_eq!(read(&goal, obs).state, State::Stale);
        obs.tick = 9;
        obs.actor.gen += 1;
        assert_eq!(read(&goal, obs).error_mm, None);
        obs.actor = actor;
        obs.frame.rotation = [0.; 4];
        assert_eq!(read(&goal, obs).state, State::Invalid);
        goal.weight = 0.0;
        assert_eq!(read(&goal, obs).state, State::Inactive);
        goal.weight = f32::NAN;
        assert_eq!(read(&goal, obs).state, State::Invalid);
    }
}
