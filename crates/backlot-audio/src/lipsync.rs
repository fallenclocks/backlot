use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{resolve_bone_id, BonePoseOverride, EntityHandle};
use serde::{Deserialize, Serialize};

/// Default exponential smoothing time constant (`28 ms`) for `dt`-invariant viseme tracking
/// (equivalent to `alpha ≈ 0.45` at 60 Hz, invariant across 30/60/120+ Hz).
pub const DEFAULT_LIPSYNC_SMOOTH_TAU_SEC: f32 = 0.028;
/// Default exponential release time constant (`60 ms`) when decaying silent entities back to neutral.
pub const DEFAULT_LIPSYNC_DECAY_TAU_SEC: f32 = 0.060;

/// Coarse procedural speech viseme bucket inferred from audio envelope & zero-crossing rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisemeKind {
    #[default]
    Silence,
    JawOpen,
    LipRound,
    LipWide,
    Fricative,
    Bilabial,
}

/// Per-frame smoothed facial animation parameters emitted by [`LipsyncAnalyzer`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct LipsyncFrame {
    pub dominant: VisemeKind,
    pub jaw_open: f32,
    pub lip_round: f32,
    pub lip_wide: f32,
    pub rms: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct SmoothedVisemeState {
    jaw_open: f32,
    lip_round: f32,
    lip_wide: f32,
    prev_rms: f32,
}

/// Real-time audio-driven procedural `FACIAL_*` bone viseme analyzer for voiced NPCs & TTS.
#[derive(Debug, Clone, Default)]
pub struct LipsyncAnalyzer {
    states: BTreeMap<EntityHandle, SmoothedVisemeState>,
}

impl LipsyncAnalyzer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_entity_count(&self) -> usize {
        self.states.len()
    }

    /// Analyze a mono PCM slice for `entity`, updating `dt`-invariant smoothed jaw/lip weights
    /// using the slice's exact duration `samples_mono.len() / sample_rate`.
    pub fn analyze_pcm_window(
        &mut self,
        entity: EntityHandle,
        samples_mono: &[f32],
        sample_rate: u32,
    ) -> LipsyncFrame {
        let dt_sec = if !samples_mono.is_empty() && sample_rate > 0 {
            samples_mono.len() as f32 / sample_rate as f32
        } else {
            1.0 / 60.0
        };
        self.analyze_pcm_window_with_dt(entity, samples_mono, sample_rate, dt_sec)
    }

    /// Analyze a mono PCM slice for `entity` using an explicit `dt_sec` elapsed step for
    /// frame-rate-invariant exponential smoothing (`alpha = 1 - exp(-dt / tau)`).
    pub fn analyze_pcm_window_with_dt(
        &mut self,
        entity: EntityHandle,
        samples_mono: &[f32],
        sample_rate: u32,
        dt_sec: f32,
    ) -> LipsyncFrame {
        let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec.clamp(0.0, 1.0)
        } else {
            0.0
        };

        if samples_mono.is_empty() || sample_rate == 0 {
            let decay = if dt > 0.0 {
                (-dt / DEFAULT_LIPSYNC_DECAY_TAU_SEC).exp()
            } else {
                1.0
            };
            let st = self.states.entry(entity).or_default();
            st.jaw_open *= decay;
            st.lip_round *= decay;
            st.lip_wide *= decay;
            st.prev_rms = 0.0;
            return LipsyncFrame {
                dominant: VisemeKind::Silence,
                jaw_open: st.jaw_open,
                lip_round: st.lip_round,
                lip_wide: st.lip_wide,
                rms: 0.0,
            };
        }

        let mut sum_sq = 0.0f32;
        let mut zcr_count = 0usize;
        let mut prev = samples_mono[0];
        for &s in samples_mono {
            if s.is_finite() {
                sum_sq += s * s;
                if (s >= 0.0) != (prev >= 0.0) {
                    zcr_count += 1;
                }
                prev = s;
            }
        }
        let rms = (sum_sq / samples_mono.len() as f32).sqrt().clamp(0.0, 1.0);
        // Zero-crossings per second divided by Nyquist frequency -> normalized [0.0, 1.0] spectral tilt.
        let zcr_hz = (zcr_count as f32 * sample_rate as f32) / (samples_mono.len() as f32 * 2.0);
        let zcr_norm = (zcr_hz / (sample_rate as f32 * 0.25)).clamp(0.0, 1.0);

        let st = self.states.entry(entity).or_default();
        let attack = (rms - st.prev_rms).max(0.0);
        st.prev_rms = rms;

        let (dominant, target_jaw, target_round, target_wide) = if rms < 0.02 {
            (VisemeKind::Silence, 0.0, 0.0, 0.0)
        } else if zcr_norm > 0.35 {
            // Sibilants / fricatives ("s", "sh", "f", "th"): slight jaw opening + wide lips.
            (
                VisemeKind::Fricative,
                (rms * 0.65).clamp(0.0, 0.35),
                0.08,
                (rms * 0.90).clamp(0.15, 0.85),
            )
        } else if attack > 0.22 && rms < 0.35 {
            // Sudden plosive/bilabial closure/release ("p", "b", "m").
            (VisemeKind::Bilabial, 0.12, 0.20, 0.05)
        } else if zcr_norm < 0.12 {
            // Deep back vowels ("oo", "oh"): rounded lips + moderate jaw drop.
            (
                VisemeKind::LipRound,
                (rms * 1.15).clamp(0.15, 0.70),
                (rms * 1.40).clamp(0.25, 0.95),
                0.05,
            )
        } else if rms > 0.35 {
            // Loud open vowel ("ah"): wide jaw drop.
            (
                VisemeKind::JawOpen,
                (rms * 1.50).clamp(0.30, 1.0),
                0.15,
                0.25,
            )
        } else {
            // Front vowel ("ee", "eh"): moderate jaw + wide lips.
            (
                VisemeKind::LipWide,
                (rms * 0.90).clamp(0.15, 0.55),
                0.05,
                (rms * 1.25).clamp(0.20, 0.85),
            )
        };

        let alpha = if dt > 0.0 {
            (1.0 - (-dt / DEFAULT_LIPSYNC_SMOOTH_TAU_SEC).exp()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        st.jaw_open += alpha * (target_jaw - st.jaw_open);
        st.lip_round += alpha * (target_round - st.lip_round);
        st.lip_wide += alpha * (target_wide - st.lip_wide);

        LipsyncFrame {
            dominant,
            jaw_open: st.jaw_open,
            lip_round: st.lip_round,
            lip_wide: st.lip_wide,
            rms,
        }
    }

    /// Decay viseme states for entities not currently speaking, returning final neutral clear frames
    /// once smoothed weights reach zero so facial overrides release cleanly.
    pub fn decay_silent_entities(
        &mut self,
        speaking: &BTreeSet<EntityHandle>,
        dt_sec: f32,
    ) -> Vec<(EntityHandle, Vec<BonePoseOverride>)> {
        let dt = if dt_sec.is_finite() && dt_sec > 0.0 {
            dt_sec.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let decay = if dt > 0.0 {
            (-dt / DEFAULT_LIPSYNC_DECAY_TAU_SEC).exp().clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mut updates = Vec::new();
        let mut remove = Vec::new();

        for (&entity, st) in &mut self.states {
            if speaking.contains(&entity) {
                continue;
            }
            st.jaw_open *= decay;
            st.lip_round *= decay;
            st.lip_wide *= decay;
            st.prev_rms = 0.0;
            if st.jaw_open < 0.005 && st.lip_round < 0.005 && st.lip_wide < 0.005 {
                let frame = LipsyncFrame::default();
                updates.push((entity, Self::to_bone_pose_overrides(&frame)));
                remove.push(entity);
            } else {
                let frame = LipsyncFrame {
                    dominant: VisemeKind::Silence,
                    jaw_open: st.jaw_open,
                    lip_round: st.lip_round,
                    lip_wide: st.lip_wide,
                    rms: 0.0,
                };
                updates.push((entity, Self::to_bone_pose_overrides(&frame)));
            }
        }
        for e in remove {
            self.states.remove(&e);
        }
        updates
    }

    /// Convert a [`LipsyncFrame`] into canonical Backlot `z_up_rh` (`-Y` forward, `+X` character
    /// left / `-X` character right, `+Z` up) `FACIAL_*` [`BonePoseOverride`] deltas.
    ///
    /// Under `PoseRetargetMode::CanonicalDelta` (`R_z(π)` into RAGE `+Y` forward, `+X` character
    /// right, `+Z` up):
    /// - Positive canonical `+X` jaw pitch opens the chin **downward** (`-Z`).
    /// - Positive `corner_x` moves `FACIAL_L_lipCorner` (`+X` canonical -> `-X` RAGE) and
    ///   `FACIAL_R_lipCorner` (`-X` canonical -> `+X` RAGE) **outward**.
    /// - Negative canonical `-Y` lip translations protrude the lips **forward** (`+Y` RAGE).
    pub fn to_bone_pose_overrides(frame: &LipsyncFrame) -> Vec<BonePoseOverride> {
        let weight = if frame.jaw_open <= 0.001 && frame.lip_round <= 0.001 && frame.lip_wide <= 0.001
        {
            0.0
        } else {
            1.0
        };
        // In canonical z_up_rh (-Y forward, +Z up), rotating the chin vector (0, -L, 0) by
        // +theta around +X yields (0, -L cos(theta), -L sin(theta)), dropping the jaw downward.
        // After R_z(π) conjugation into RAGE (+Y forward), this becomes -theta around +X, which
        // likewise drops the RAGE chin (0, +L, 0) downward (-Z).
        let half_jaw_angle = frame.jaw_open * 0.22;
        let jaw_rot = [half_jaw_angle.sin(), 0.0, 0.0, half_jaw_angle.cos()];
        let corner_x = frame.lip_wide * 0.012 - frame.lip_round * 0.009;
        let corner_y_fwd = -frame.lip_round * 0.008;

        vec![
            BonePoseOverride {
                bone_id: resolve_bone_id("FACIAL_jaw"),
                local_translation: Some([0.0, 0.0, -frame.jaw_open * 0.018]),
                local_rotation: Some(jaw_rot),
                local_scale: None,
                weight,
            },
            BonePoseOverride {
                bone_id: resolve_bone_id("FACIAL_L_lipCorner"),
                local_translation: Some([corner_x, corner_y_fwd, 0.0]),
                local_rotation: None,
                local_scale: None,
                weight,
            },
            BonePoseOverride {
                bone_id: resolve_bone_id("FACIAL_R_lipCorner"),
                local_translation: Some([-corner_x, corner_y_fwd, 0.0]),
                local_rotation: None,
                local_scale: None,
                weight,
            },
            BonePoseOverride {
                bone_id: resolve_bone_id("FACIAL_upperLipCenter"),
                local_translation: Some([0.0, -frame.lip_round * 0.006, frame.jaw_open * 0.004]),
                local_rotation: None,
                local_scale: None,
                weight,
            },
            BonePoseOverride {
                bone_id: resolve_bone_id("FACIAL_lowerLipCenter"),
                local_translation: Some([0.0, -frame.lip_round * 0.005, -frame.jaw_open * 0.010]),
                local_rotation: None,
                local_scale: None,
                weight,
            },
        ]
    }
}
