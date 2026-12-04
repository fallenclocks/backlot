//! Continuous click-free procedural and looping-bed foley bus for breath, whisper,
//! and skin/cloth friction modulation on the audio mix thread.

use serde::{Deserialize, Serialize};

use crate::pcm::AudioClipBuffer;

/// Default exponential smoothing time constant (`25 ms`) for click-free parameter transitions.
pub const DEFAULT_FOLEY_SMOOTH_TAU_SEC: f32 = 0.025;

/// Continuous real-time modulation parameters driving [`ContinuousFoleyBus`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoiceParamUpdate {
    pub breath_rate_hz: f32,
    pub breath_depth: f32,
    pub whisper_gain: f32,
    pub friction_velocity_mps: f32,
    pub garment_roughness: f32,
    pub exertion: f32,
    pub arousal: f32,
}

impl Default for VoiceParamUpdate {
    fn default() -> Self {
        Self {
            breath_rate_hz: 0.25,
            breath_depth: 0.0,
            whisper_gain: 0.0,
            friction_velocity_mps: 0.0,
            garment_roughness: 0.35,
            exertion: 0.0,
            arousal: 0.0,
        }
    }
}

#[inline]
fn sanitize_range(v: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        fallback
    }
}

impl VoiceParamUpdate {
    /// Clamp every field to finite, physically valid ranges so NaN/Inf inputs can never poison DSP state.
    pub fn sanitized(&self) -> Self {
        Self {
            breath_rate_hz: sanitize_range(self.breath_rate_hz, 0.05, 4.5, 0.25),
            breath_depth: sanitize_range(self.breath_depth, 0.0, 1.0, 0.0),
            whisper_gain: sanitize_range(self.whisper_gain, 0.0, 1.0, 0.0),
            friction_velocity_mps: sanitize_range(self.friction_velocity_mps, 0.0, 12.0, 0.0),
            garment_roughness: sanitize_range(self.garment_roughness, 0.0, 1.0, 0.35),
            exertion: sanitize_range(self.exertion, 0.0, 1.0, 0.0),
            arousal: sanitize_range(self.arousal, 0.0, 1.0, 0.0),
        }
    }

    #[inline]
    fn has_audible_energy(&self) -> bool {
        self.breath_depth > 1e-5
            || self.whisper_gain > 1e-5
            || self.friction_velocity_mps > 1e-5
    }
}

/// Looping bed slot supported by [`ContinuousFoleyBus`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FoleyBedKind {
    Breath,
    Whisper,
    Friction,
}

#[derive(Debug, Clone)]
struct LoopingBed {
    clip: AudioClipBuffer,
    cursor: f64,
}

impl LoopingBed {
    fn new(clip: AudioClipBuffer) -> Option<Self> {
        if clip.sample_rate == 0 || clip.samples_mono.is_empty() {
            None
        } else {
            Some(Self { clip, cursor: 0.0 })
        }
    }

    #[inline]
    fn next_sample(&mut self, output_sample_rate: f64, rate_scale: f64) -> f32 {
        let len = self.clip.samples_mono.len();
        if len == 0 {
            return 0.0;
        }
        let len_f = len as f64;
        if self.cursor >= len_f || !self.cursor.is_finite() {
            self.cursor = self.cursor.rem_euclid(len_f);
        }
        let i0 = (self.cursor.floor() as usize).min(len - 1);
        let i1 = if i0 + 1 < len { i0 + 1 } else { 0 };
        let frac = (self.cursor - i0 as f64) as f32;
        let s0 = self.clip.samples_mono[i0];
        let s1 = self.clip.samples_mono[i1];
        let out = s0 + (s1 - s0) * frac;

        let step = (f64::from(self.clip.sample_rate) * rate_scale.clamp(0.25, 4.0))
            / output_sample_rate.max(8_000.0);
        self.cursor += step;
        if self.cursor >= len_f {
            self.cursor -= len_f;
        }
        if out.is_finite() {
            out
        } else {
            0.0
        }
    }
}

/// Deterministic zero-allocation Paul Kellet 7-stage pink noise generator.
#[derive(Debug, Clone)]
struct PinkNoiseGen {
    rng_state: u64,
    b0: f32,
    b1: f32,
    b2: f32,
    b3: f32,
    b4: f32,
    b5: f32,
    b6: f32,
}

impl PinkNoiseGen {
    fn new(seed: u64) -> Self {
        Self {
            rng_state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed },
            b0: 0.0,
            b1: 0.0,
            b2: 0.0,
            b3: 0.0,
            b4: 0.0,
            b5: 0.0,
            b6: 0.0,
        }
    }

    #[inline]
    fn next_white(&mut self) -> f32 {
        // xorshift64* deterministic fast PRNG -> uniform [-1.0, 1.0].
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        let out = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let unit = ((out >> 40) as f32) * (1.0 / 8_388_608.0) - 1.0;
        unit.clamp(-1.0, 1.0)
    }

    #[inline]
    fn next_pink_and_white(&mut self) -> (f32, f32) {
        let w = self.next_white();
        self.b0 = 0.99886 * self.b0 + w * 0.0555179;
        self.b1 = 0.99332 * self.b1 + w * 0.0750759;
        self.b2 = 0.96900 * self.b2 + w * 0.153_852;
        self.b3 = 0.86650 * self.b3 + w * 0.3104856;
        self.b4 = 0.55000 * self.b4 + w * 0.5329522;
        self.b5 = -0.7616 * self.b5 - w * 0.0168980;
        let pink = (self.b0 + self.b1 + self.b2 + self.b3 + self.b4 + self.b5 + self.b6
            + w * 0.5362)
            * 0.11;
        self.b6 = w * 0.115926;
        (pink.clamp(-1.0, 1.0), w)
    }
}

/// Simple unconditionally stable 1-pole bandpass filter (1-pole HPF -> 1-pole LPF).
#[derive(Debug, Clone, Default)]
struct OnePoleBandpass {
    hp_prev_in: f32,
    hp_prev_out: f32,
    lp_state: f32,
}

impl OnePoleBandpass {
    #[inline]
    fn process(&mut self, input: f32, hp_hz: f32, lp_hz: f32, sr: f32) -> f32 {
        let inv_sr = sr.max(8_000.0).recip();
        let hp_rc = (2.0 * std::f32::consts::PI * hp_hz.max(20.0)).recip();
        let hp_a = hp_rc / (hp_rc + inv_sr);
        let hp_out = hp_a * (self.hp_prev_out + input - self.hp_prev_in);
        self.hp_prev_in = input;
        self.hp_prev_out = hp_out;

        let lp_w = 2.0 * std::f32::consts::PI * lp_hz.max(hp_hz + 50.0) * inv_sr;
        let lp_alpha = lp_w / (1.0 + lp_w);
        self.lp_state += lp_alpha * (hp_out - self.lp_state);
        self.lp_state
    }
}

/// Click-free continuous foley synthesizer & looping-bed mixer for breath, whisper,
/// and skin/garment friction layers.
///
/// Designed for zero steady-state allocations on `"backlot-audio-mix"` via [`Self::render_foley_into`]
/// and [`Self::mix_foley_into_stereo`].
#[derive(Debug, Clone)]
pub struct ContinuousFoleyBus {
    sample_rate: u32,
    smooth_tau_sec: f32,
    smooth_coeff: f32,
    procedural_fallback_enabled: bool,
    target: VoiceParamUpdate,
    current: VoiceParamUpdate,
    breath_phase: f32,
    noise: PinkNoiseGen,
    breath_bp: OnePoleBandpass,
    whisper_bp: OnePoleBandpass,
    friction_bp: OnePoleBandpass,
    breath_bed: Option<LoopingBed>,
    whisper_bed: Option<LoopingBed>,
    friction_bed: Option<LoopingBed>,
}

impl Default for ContinuousFoleyBus {
    fn default() -> Self {
        Self::new(crate::spatial::DEFAULT_OUTPUT_SAMPLE_RATE)
    }
}

impl ContinuousFoleyBus {
    /// Create a new [`ContinuousFoleyBus`] at `sample_rate` Hz with `tau = 25 ms` smoothing
    /// and procedural noise fallback disabled (`false`) by default so un-bedded scenes stay silent.
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.clamp(8_000, 192_000);
        let tau = DEFAULT_FOLEY_SMOOTH_TAU_SEC;
        let coeff = Self::compute_smooth_coeff(sr, tau);
        let init = VoiceParamUpdate::default();
        Self {
            sample_rate: sr,
            smooth_tau_sec: tau,
            smooth_coeff: coeff,
            procedural_fallback_enabled: false,
            target: init,
            current: init,
            breath_phase: 0.0,
            noise: PinkNoiseGen::new(0xBACC_1077_F01E_0001),
            breath_bp: OnePoleBandpass::default(),
            whisper_bp: OnePoleBandpass::default(),
            friction_bp: OnePoleBandpass::default(),
            breath_bed: None,
            whisper_bed: None,
            friction_bed: None,
        }
    }

    #[inline]
    fn compute_smooth_coeff(sample_rate: u32, tau_sec: f32) -> f32 {
        let sr = sample_rate.max(8_000) as f32;
        let tau = tau_sec.max(1e-4);
        (1.0 - (-1.0 / (sr * tau)).exp()).clamp(1e-6, 1.0)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.clamp(8_000, 192_000);
        self.smooth_coeff = Self::compute_smooth_coeff(self.sample_rate, self.smooth_tau_sec);
    }

    pub fn smooth_tau_sec(&self) -> f32 {
        self.smooth_tau_sec
    }

    pub fn set_smooth_tau_sec(&mut self, tau_sec: f32) {
        self.smooth_tau_sec = if tau_sec.is_finite() {
            tau_sec.clamp(0.001, 1.0)
        } else {
            DEFAULT_FOLEY_SMOOTH_TAU_SEC
        };
        self.smooth_coeff = Self::compute_smooth_coeff(self.sample_rate, self.smooth_tau_sec);
    }

    /// Update the target continuous modulation parameters (smoothed per-sample with `tau = 25 ms`).
    pub fn set_target_params(&mut self, params: VoiceParamUpdate) {
        self.target = params.sanitized();
    }

    pub fn target_params(&self) -> VoiceParamUpdate {
        self.target
    }

    pub fn current_params(&self) -> VoiceParamUpdate {
        self.current
    }

    /// Enable or disable procedural pink/white noise fallback for foley slots that have no
    /// decoded `.wav`/`.ogg` looping bed attached. Defaults to `false` (exact silence).
    pub fn set_procedural_fallback_enabled(&mut self, enabled: bool) {
        self.procedural_fallback_enabled = enabled;
    }

    /// Returns `true` when procedural noise fallback is explicitly enabled for un-bedded slots.
    pub fn procedural_fallback_enabled(&self) -> bool {
        self.procedural_fallback_enabled
    }

    /// Attach a pack-bundled decoded `.wav`/`.ogg` looping bed for `kind`.
    /// Passing an empty or zero-rate clip clears the bed (silent unless procedural fallback is enabled).
    pub fn attach_bed(&mut self, kind: FoleyBedKind, clip: AudioClipBuffer) {
        let bed = LoopingBed::new(clip);
        match kind {
            FoleyBedKind::Breath => self.breath_bed = bed,
            FoleyBedKind::Whisper => self.whisper_bed = bed,
            FoleyBedKind::Friction => self.friction_bed = bed,
        }
    }

    /// Clear a looping bed (silent unless procedural synthesis fallback is explicitly enabled).
    pub fn clear_bed(&mut self, kind: FoleyBedKind) {
        match kind {
            FoleyBedKind::Breath => self.breath_bed = None,
            FoleyBedKind::Whisper => self.whisper_bed = None,
            FoleyBedKind::Friction => self.friction_bed = None,
        }
    }

    pub fn has_bed(&self, kind: FoleyBedKind) -> bool {
        match kind {
            FoleyBedKind::Breath => self.breath_bed.is_some(),
            FoleyBedKind::Whisper => self.whisper_bed.is_some(),
            FoleyBedKind::Friction => self.friction_bed.is_some(),
        }
    }

    /// Returns `true` if at least one decoded looping foley bed is attached.
    #[inline]
    pub fn has_any_bed(&self) -> bool {
        self.breath_bed.is_some() || self.whisper_bed.is_some() || self.friction_bed.is_some()
    }

    /// Returns `true` when there is a valid audio source (attached bed or explicitly enabled
    /// procedural fallback) and either target or smoothed state has non-negligible energy.
    #[inline]
    pub fn is_active(&self) -> bool {
        if !self.procedural_fallback_enabled && !self.has_any_bed() {
            return false;
        }
        self.target.has_audible_energy() || self.current.has_audible_energy()
    }

    #[inline]
    fn step_smoothing(&mut self) {
        let c = self.smooth_coeff;
        self.current.breath_rate_hz += c * (self.target.breath_rate_hz - self.current.breath_rate_hz);
        self.current.breath_depth += c * (self.target.breath_depth - self.current.breath_depth);
        self.current.whisper_gain += c * (self.target.whisper_gain - self.current.whisper_gain);
        self.current.friction_velocity_mps +=
            c * (self.target.friction_velocity_mps - self.current.friction_velocity_mps);
        self.current.garment_roughness +=
            c * (self.target.garment_roughness - self.current.garment_roughness);
        self.current.exertion += c * (self.target.exertion - self.current.exertion);
        self.current.arousal += c * (self.target.arousal - self.current.arousal);
    }

    #[inline]
    fn next_sample(&mut self) -> f32 {
        self.step_smoothing();

        if !self.current.has_audible_energy() {
            return 0.0;
        }

        let sr = self.sample_rate as f32;
        let sr_f64 = f64::from(self.sample_rate);
        let cur = self.current;

        // Asymmetric inhale/exhale breath cycle modulated by exertion and arousal.
        let eff_rate =
            (cur.breath_rate_hz * (1.0 + 0.65 * cur.exertion + 0.35 * cur.arousal)).clamp(0.05, 5.0);
        self.breath_phase += eff_rate / sr;
        if self.breath_phase >= 1.0 {
            self.breath_phase -= self.breath_phase.floor();
        }
        let inhale_end = 0.42f32;
        let exhale_end = (0.88 + 0.10 * cur.exertion).min(0.98);
        let breath_env = if self.breath_phase < inhale_end {
            let p = self.breath_phase / inhale_end;
            (std::f32::consts::PI * p).sin() * 0.78
        } else if self.breath_phase < exhale_end {
            let p = (self.breath_phase - inhale_end) / (exhale_end - inhale_end);
            (std::f32::consts::PI * p).sin()
        } else {
            0.0
        };

        let (pink, white) = if self.procedural_fallback_enabled {
            self.noise.next_pink_and_white()
        } else {
            (0.0, 0.0)
        };

        // 1. Breath layer (pack looping bed, or opt-in filtered pink airflow fallback).
        let breath_gain =
            (cur.breath_depth * (0.28 + 0.24 * cur.exertion + 0.16 * cur.arousal)).clamp(0.0, 0.75);
        let breath_out = if breath_gain > 1e-6 {
            if let Some(ref mut bed) = self.breath_bed {
                bed.next_sample(sr_f64, 1.0 + 0.08 * f64::from(cur.exertion))
                    * breath_env
                    * breath_gain
            } else if self.procedural_fallback_enabled {
                let hp = 160.0 + 90.0 * cur.exertion;
                let lp = 1150.0 + 900.0 * cur.exertion + 350.0 * cur.arousal;
                self.breath_bp.process(pink, hp, lp, sr) * breath_env * breath_gain
            } else {
                0.0
            }
        } else {
            0.0
        };

        // 2. Whisper layer (pack looping bed, or opt-in airy sibilant noise fallback).
        let whisper_gain = (cur.whisper_gain * (0.30 + 0.18 * cur.arousal)).clamp(0.0, 0.65);
        let whisper_out = if whisper_gain > 1e-6 {
            if let Some(ref mut bed) = self.whisper_bed {
                bed.next_sample(sr_f64, 1.0) * (0.35 + 0.65 * breath_env) * whisper_gain
            } else if self.procedural_fallback_enabled {
                let airy = pink * 0.65 + white * 0.35;
                self.whisper_bp.process(airy, 850.0, 4600.0, sr)
                    * (0.35 + 0.65 * breath_env)
                    * whisper_gain
            } else {
                0.0
            }
        } else {
            0.0
        };

        // 3. Skin & garment friction layer (pack looping bed, or opt-in velocity-driven noise fallback).
        let vel_norm = (cur.friction_velocity_mps / (1.0 + cur.friction_velocity_mps)).clamp(0.0, 1.0);
        let friction_gain =
            (vel_norm * (0.18 + 0.34 * cur.garment_roughness)).clamp(0.0, 0.65);
        let friction_out = if friction_gain > 1e-6 {
            if let Some(ref mut bed) = self.friction_bed {
                bed.next_sample(sr_f64, 0.75 + 0.50 * f64::from(vel_norm)) * friction_gain
            } else if self.procedural_fallback_enabled {
                let blend = pink * (1.0 - 0.55 * cur.garment_roughness)
                    + white * (0.55 * cur.garment_roughness);
                let hp = 220.0 + 950.0 * cur.garment_roughness;
                let lp = 1050.0 + 2600.0 * cur.garment_roughness + 600.0 * vel_norm;
                self.friction_bp.process(blend, hp, lp, sr) * friction_gain
            } else {
                0.0
            }
        } else {
            0.0
        };

        let mixed = (breath_out + whisper_out + friction_out).tanh();
        if mixed.is_finite() {
            mixed
        } else {
            0.0
        }
    }

    /// Render continuous mono foley directly into `out_mono` with zero allocations.
    pub fn render_foley_into(&mut self, out_mono: &mut [f32]) {
        if !self.is_active() {
            out_mono.fill(0.0);
            return;
        }
        for sample in out_mono.iter_mut() {
            *sample = self.next_sample();
        }
    }

    /// Mix continuous foley additively into an interleaved stereo buffer (`[L, R, ...]`) with
    /// zero allocations.
    pub fn mix_foley_into_stereo(
        &mut self,
        out_interleaved: &mut [f32],
        left_gain: f32,
        right_gain: f32,
    ) {
        if !self.is_active() {
            return;
        }
        let gl = if left_gain.is_finite() {
            left_gain.clamp(0.0, 2.0)
        } else {
            0.0
        };
        let gr = if right_gain.is_finite() {
            right_gain.clamp(0.0, 2.0)
        } else {
            0.0
        };
        let frames = out_interleaved.len() / 2;
        for f in 0..frames {
            let s = self.next_sample();
            out_interleaved[f * 2] += s * gl;
            out_interleaved[f * 2 + 1] += s * gr;
        }
    }
}
