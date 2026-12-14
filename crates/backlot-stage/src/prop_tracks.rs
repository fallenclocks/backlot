//! Off-fiber authoring and replay of one prop trajectory with synchronized contacts.
//! All tick ranges are inclusive. Fades extend *outside* full-strength windows.
//! This module emits targets, never live entity commands or pack writes.

use std::{
    collections::{BTreeSet, VecDeque},
    path::{Path, PathBuf},
};

use backlot_bridge::{write_file_atomic, TransformPod};
use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactKind {
    Giver,
    Receiver,
    Support,
}

/// Policy for downstream correction. The authored prop pose always remains unique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionMode {
    /// Keep the prop trajectory fixed and correct the follower.
    Leader,
    /// Distribute the residual between the two participants.
    Shared,
    /// Enforce minimum separation without pulling a distant contact closer.
    Spacing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactTrack {
    pub id: String,
    pub kind: ContactKind,
    pub start: u32,
    pub end: u32,
    pub fade_in: u32,
    pub fade_out: u32,
    pub mode: CorrectionMode,
    pub local_m: [f32; 3],
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl ContactTrack {
    fn sample(&self, tick: u32, world: TransformPod) -> ContactSample {
        let active = (self.start..=self.end).contains(&tick);
        let weight = if active {
            1.0
        } else {
            let (distance, duration) = if tick < self.start {
                (self.start - tick, self.fade_in)
            } else {
                (tick - self.end, self.fade_out)
            };
            if distance >= duration {
                0.0
            } else {
                smooth(1.0 - distance as f32 / duration as f32)
            }
        };
        let target = world.position_vec3() + world.rotation_quat() * Vec3::from_array(self.local_m);
        ContactSample {
            id: self.id.clone(),
            kind: self.kind,
            mode: self.mode,
            active,
            weight,
            target_m: target.to_array(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropKey {
    pub tick: u32,
    pub world: TransformPod,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropTrack {
    pub schema_version: u32,
    pub pack_id: String,
    pub scene_id: String,
    pub prop_id: String,
    pub fps: u32,
    pub keys: Vec<PropKey>,
    pub contacts: Vec<ContactTrack>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContactSample {
    pub id: String,
    pub kind: ContactKind,
    pub mode: CorrectionMode,
    pub active: bool,
    pub weight: f32,
    pub target_m: [f32; 3],
}

impl ContactSample {
    /// Return follower and leader deltas in metres for a signed error along
    /// the contact normal. Positive is clearance, negative is penetration.
    /// A solver must reconcile all leader suggestions before moving a prop.
    pub fn correction_m(&self, gap_m: f32) -> (f32, f32) {
        let residual = gap_m * self.weight;
        match self.mode {
            CorrectionMode::Leader => (-residual, 0.0),
            CorrectionMode::Shared => (-0.5 * residual, 0.5 * residual),
            CorrectionMode::Spacing => (-residual.min(0.0), 0.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropSample {
    pub tick: u32,
    pub world: TransformPod,
    pub contacts: Vec<ContactSample>,
}

impl PropTrack {
    fn identity(&self) -> (&str, &str, &str) {
        (&self.pack_id, &self.scene_id, &self.prop_id)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1
            || self.fps == 0
            || [&self.pack_id, &self.scene_id, &self.prop_id]
                .iter()
                .any(|s| s.trim().is_empty())
        {
            return Err(
                "expected track schema 1, positive fps and pack, scene and prop IDs".into(),
            );
        }
        if self.keys.is_empty()
            || self
                .keys
                .windows(2)
                .any(|pair| pair[0].tick >= pair[1].tick)
        {
            return Err("prop keys must be nonempty and strictly increasing".into());
        }
        for key in &self.keys {
            let q = glam::Quat::from_array(key.world.rotation);
            if !key.world.position_vec3().is_finite()
                || !q.is_finite()
                || (q.length_squared() - 1.0).abs() > 1e-3
            {
                return Err(format!("invalid world transform at tick {}", key.tick));
            }
        }
        let first = self.keys[0].tick;
        let last = self.keys[self.keys.len() - 1].tick;
        let mut ids = BTreeSet::new();
        let mut windows = Vec::new();
        for c in &self.contacts {
            if c.id.trim().is_empty() || !ids.insert(c.id.as_str()) {
                return Err(format!("empty or repeated contact ID '{}'", c.id));
            }
            if c.start < first
                || c.end > last
                || c.start > c.end
                || !Vec3::from_array(c.local_m).is_finite()
            {
                return Err(format!("invalid interval or offset for {}", c.id));
            }
            windows.push((c.start, c.end));
        }
        // Fades cannot cover an unsupported interval. Work in intervals so even
        // sparse timelines with very large absolute ticks have bounded cost.
        windows.sort_unstable();
        let mut next = u64::from(first);
        for (start, end) in windows {
            if u64::from(start) > next {
                return Err(format!("unsupported prop at tick {next}"));
            }
            next = next.max(u64::from(end) + 1);
        }
        if next <= u64::from(last) {
            return Err(format!("unsupported prop at tick {next}"));
        }
        // Require all giving grips to precede the receivers and a common
        // full-strength interval before release. Single-role carries are valid.
        let grips = |kind| self.contacts.iter().filter(move |c| c.kind == kind);
        if let (Some(giver_end), Some(receiver_start)) = (
            grips(ContactKind::Giver).map(|c| c.end).max(),
            grips(ContactKind::Receiver).map(|c| c.start).min(),
        ) {
            let giver_first_release = grips(ContactKind::Giver)
                .map(|c| c.end)
                .min()
                .unwrap_or(giver_end);
            if grips(ContactKind::Giver).any(|c| c.start >= receiver_start)
                || grips(ContactKind::Receiver)
                    .any(|c| c.start > giver_first_release || c.end <= giver_end)
            {
                return Err("expected giver, overlapping grips, then receiver release".into());
            }
            let receiver_end = grips(ContactKind::Receiver)
                .map(|c| c.end)
                .max()
                .unwrap_or_default();
            if grips(ContactKind::Support).any(|c| c.start <= giver_end || c.start > receiver_end) {
                return Err(
                    "support must engage after giver release and before receiver release".into(),
                );
            }
        }
        Ok(())
    }

    pub fn sample(&self, tick: u32) -> Result<PropSample, String> {
        self.validate()?;
        self.sample_validated(tick)
    }

    fn sample_validated(&self, tick: u32) -> Result<PropSample, String> {
        let world = match self.keys.binary_search_by_key(&tick, |k| k.tick) {
            Ok(i) => self.keys[i].world,
            Err(i) if i > 0 && i < self.keys.len() => {
                let a = self.keys[i - 1];
                let b = self.keys[i];
                let t = smooth((tick - a.tick) as f32 / (b.tick - a.tick) as f32);
                TransformPod::from_glam(
                    a.world.position_vec3().lerp(b.world.position_vec3(), t),
                    a.world
                        .rotation_quat()
                        .slerp(b.world.rotation_quat(), t)
                        .normalize(),
                )
            }
            _ => return Err(format!("tick {tick} outside the prop track")),
        };
        let contacts: Vec<_> = self
            .contacts
            .iter()
            .map(|c| c.sample(tick, world))
            .collect();
        if !world.position_vec3().is_finite()
            || contacts
                .iter()
                .any(|c| !Vec3::from_array(c.target_m).is_finite())
        {
            return Err(format!("non-finite contact target at tick {tick}"));
        }
        Ok(PropSample {
            tick,
            world,
            contacts,
        })
    }
}

/// Off-fiber playback owns one preview pose. Cancel returns the final pose
/// and all influenced contacts once for teardown, including any fading grips.
#[derive(Debug)]
pub struct TrackPreview<'a> {
    track: &'a PropTrack,
    current: Option<PropSample>,
}

impl<'a> TrackPreview<'a> {
    pub fn new(track: &'a PropTrack, tick: u32) -> Result<Self, String> {
        Ok(Self {
            track,
            current: Some(track.sample(tick)?),
        })
    }

    pub fn seek(&mut self, tick: u32) -> Result<&PropSample, String> {
        if self.current.is_none() {
            return Err("preview cancelled".into());
        }
        Ok(self.current.insert(self.track.sample_validated(tick)?))
    }

    pub fn cancel(&mut self) -> Option<PropSample> {
        let mut final_pose = self.current.take()?;
        final_pose.contacts.retain(|c| c.weight > 0.0);
        Some(final_pose)
    }
}

/// Editor history is local to one pack, scene and prop. The host provides
/// trusted override paths outside the source pack. Track IDs are never paths.
#[derive(Debug)]
pub struct TrackDraft {
    current: PropTrack,
    saved: PropTrack,
    undo: VecDeque<PropTrack>,
    redo: Vec<PropTrack>,
    destination: Option<PathBuf>,
}

impl TrackDraft {
    pub fn new(track: PropTrack) -> Result<Self, String> {
        track.validate()?;
        Ok(Self {
            saved: track.clone(),
            current: track,
            undo: VecDeque::new(),
            redo: Vec::new(),
            destination: None,
        })
    }

    /// Open a saved local override. For source pack data, use Self::new.
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let mut draft = Self::new(serde_json::from_slice(&bytes).map_err(|e| e.to_string())?)?;
        draft.destination = Some(path.to_owned());
        Ok(draft)
    }

    pub fn track(&self) -> &PropTrack {
        &self.current
    }
    pub fn is_dirty(&self) -> bool {
        self.current != self.saved
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Commit one completed drag or accepted batch. Preview transient edits on
    /// a clone of track() until the whole change is ready for validation.
    pub fn edit(&mut self, next: PropTrack) -> Result<bool, String> {
        if next.identity() != self.current.identity() {
            return Err("use switch to replace the active pack, scene or prop".into());
        }
        if next == self.current {
            return Ok(false);
        }
        next.validate()?;
        if self.undo.len() == 64 {
            self.undo.pop_front();
        }
        self.undo
            .push_back(std::mem::replace(&mut self.current, next));
        self.redo.clear();
        Ok(true)
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop_back() else {
            return false;
        };
        self.redo
            .push(std::mem::replace(&mut self.current, previous));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo
            .push_back(std::mem::replace(&mut self.current, next));
        true
    }

    pub fn switch(&mut self, next: PropTrack) -> Result<(), String> {
        if self.is_dirty() {
            return Err("unsaved prop track, retry or save as before switching".into());
        }
        *self = Self::new(next)?;
        Ok(())
    }

    /// Save only to a caller-selected local override. Remember the attempted
    /// destination even on failure so retry requires no new selection.
    pub fn save_as(&mut self, path: &Path) -> Result<(), String> {
        self.destination = Some(path.to_owned());
        self.retry()
    }

    pub fn retry(&mut self) -> Result<(), String> {
        let path = self
            .destination
            .as_deref()
            .ok_or("select a local override path first")?;
        let bytes = serde_json::to_vec_pretty(&self.current).map_err(|e| e.to_string())?;
        write_file_atomic(path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        self.saved.clone_from(&self.current);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
