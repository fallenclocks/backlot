use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering},
        mpsc, Arc, Mutex, TryLockError,
    },
    thread,
};

use backlot_bridge::{EntityHandle, TransformPod, WorldSnapshot};
use serde::{Deserialize, Serialize};

use crate::{
    foley::{ContinuousFoleyBus, FoleyBedKind, VoiceParamUpdate},
    output::{open_live_or_null_sink, AudioOutputSink, NullAudioSink, OutputBackendKind},
    pcm::AudioClipBuffer,
};

/// Maximum simultaneous mixing voices permitted by [`AudioMixer`].
pub const MAX_ACTIVE_VOICES: usize = 64;
/// Default stereo mixing output rate in Hz.
pub const DEFAULT_OUTPUT_SAMPLE_RATE: u32 = 48_000;
/// Maximum buffered duration (seconds) for a streaming PCM voice before oldest samples are dropped.
pub const STREAM_MAX_BUFFER_SEC: usize = 10;
/// Default continuous silence timeout (seconds) before an unclosed stalled streaming voice is reaped.
pub const STREAM_IDLE_TIMEOUT_SEC: f32 = 5.0;

const CONTROL_CHANNEL_CAPACITY: usize = 2048;
const TRIPLE_INDEX_MASK: u8 = 0b0011;
const TRIPLE_FRESH_BIT: u8 = 0b0100;

/// Sub-mix bus classification for independent volume scaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioBus {
    Master,
    Voice,
    #[default]
    Sfx,
    Radio,
    Ambient,
}

impl AudioBus {
    /// Parse a canonical bus name (defaults to `Sfx` if unknown).
    pub fn from_canonical_name(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "master" => Self::Master,
            "voice" | "speech" => Self::Voice,
            "radio" => Self::Radio,
            "ambient" => Self::Ambient,
            _ => Self::Sfx,
        }
    }
}

/// 3D spatial anchor binding for an active voice.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub enum AudioAttachment {
    #[default]
    NonSpatial,
    WorldPosition([f32; 3]),
    Entity {
        handle: EntityHandle,
        bone_id: Option<u16>,
        offset: [f32; 3],
    },
}

/// Listener position, orthonormal right/forward/up basis vectors, and interior ID.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListenerPose {
    pub position: [f32; 3],
    pub forward: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub interior_id: u32,
}

impl Default for ListenerPose {
    fn default() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            forward: [0.0, 1.0, 0.0],
            right: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            interior_id: 0,
        }
    }
}

fn rotate_vec_by_quat_xyzw(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let qx = q[0];
    let qy = q[1];
    let qz = q[2];
    let qw = q[3];
    let norm_sq = qx * qx + qy * qy + qz * qz + qw * qw;
    if !norm_sq.is_finite() || norm_sq < 1e-8 {
        return v;
    }
    let inv = norm_sq.sqrt().recip();
    let (qx, qy, qz, qw) = (qx * inv, qy * inv, qz * inv, qw * inv);
    // t = 2 * cross(q.xyz, v); v' = v + q.w * t + cross(q.xyz, t)
    let tx = 2.0 * (qy * v[2] - qz * v[1]);
    let ty = 2.0 * (qz * v[0] - qx * v[2]);
    let tz = 2.0 * (qx * v[1] - qy * v[0]);
    let cx = qy * tz - qz * ty;
    let cy = qz * tx - qx * tz;
    let cz = qx * ty - qy * tx;
    [
        v[0] + qw * tx + cx,
        v[1] + qw * ty + cy,
        v[2] + qw * tz + cz,
    ]
}

impl ListenerPose {
    /// Extract world listener pose from a RAGE world transform (`+X` right, `+Y` forward, `+Z` up).
    pub fn from_transform(t: TransformPod, interior_id: u32) -> Self {
        Self {
            position: t.position,
            right: rotate_vec_by_quat_xyzw(t.rotation, [1.0, 0.0, 0.0]),
            forward: rotate_vec_by_quat_xyzw(t.rotation, [0.0, 1.0, 0.0]),
            up: rotate_vec_by_quat_xyzw(t.rotation, [0.0, 0.0, 1.0]),
            interior_id,
        }
    }
}

/// Compact world position & interior ID for a single audio-emitting entity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioEntityPose {
    pub handle: EntityHandle,
    pub position: [f32; 3],
    pub interior_id: u32,
}

/// Compact per-tick spatial update for [`AudioMixer`] / [`AudioEngine`], carrying only listener
/// pose + active emitting entity/bone positions (eliminating full [`WorldSnapshot`] clones).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AudioWorldUpdate {
    pub listener: ListenerPose,
    pub entities: Vec<AudioEntityPose>,
    /// Optional resolved bone positions `(entity, bone_id, world_position)` for bone-attached voices.
    pub bones: Vec<(EntityHandle, u16, [f32; 3])>,
}

impl AudioWorldUpdate {
    /// Extract the active [`ListenerPose`] from a [`WorldSnapshot`].
    pub fn listener_from_world(world: &WorldSnapshot) -> ListenerPose {
        if let Some(t) = world.listener_transform {
            ListenerPose::from_transform(t, world.interior_id)
        } else if let Some(player) = world.actors.iter().find(|a| a.handle == world.player_handle) {
            let interior = if player.interior_id != 0 {
                player.interior_id
            } else {
                world.interior_id
            };
            ListenerPose::from_transform(player.root, interior)
        } else {
            ListenerPose {
                interior_id: world.interior_id,
                ..ListenerPose::default()
            }
        }
    }

    /// Build a compact [`AudioWorldUpdate`] containing all actors from `world` (without cloning
    /// `WorldSnapshot`, vehicles, anchors, witnesses, or unneeded bones).
    pub fn from_world_snapshot(world: &WorldSnapshot) -> Self {
        let listener = Self::listener_from_world(world);
        let entities = world
            .actors
            .iter()
            .map(|a| AudioEntityPose {
                handle: a.handle,
                position: a.root.position,
                interior_id: a.interior_id,
            })
            .collect();
        Self {
            listener,
            entities,
            bones: Vec::new(),
        }
    }

    /// Build a minimal [`AudioWorldUpdate`] containing ONLY the listener pose and the specific
    /// active emitting `(EntityHandle, Option<bone_id>)` targets present in `world`.
    pub fn from_world_snapshot_for_targets(
        world: &WorldSnapshot,
        targets: &[(EntityHandle, Option<u16>)],
    ) -> Self {
        let listener = Self::listener_from_world(world);
        if targets.is_empty() {
            return Self {
                listener,
                entities: Vec::new(),
                bones: Vec::new(),
            };
        }
        let mut entities = Vec::with_capacity(targets.len());
        let mut bones = Vec::new();
        for &(handle, bone_id) in targets {
            let Some(actor) = world.actors.iter().find(|a| a.handle == handle) else {
                continue;
            };
            if !entities.iter().any(|e: &AudioEntityPose| e.handle == handle) {
                entities.push(AudioEntityPose {
                    handle,
                    position: actor.root.position,
                    interior_id: actor.interior_id,
                });
            }
            if let Some(bid) = bone_id {
                if !bones.iter().any(|(h, id, _)| *h == handle && *id == bid) {
                    let start = actor.bone_slice.0 as usize;
                    let end = start
                        .saturating_add(usize::from(actor.bone_slice.1))
                        .min(world.bones.len());
                    if let Some((_, tr)) = world
                        .bones
                        .get(start..end)
                        .and_then(|slice| slice.iter().find(|(id, _)| *id == bid))
                    {
                        bones.push((handle, bid, tr.position));
                    }
                }
            }
        }
        Self {
            listener,
            entities,
            bones,
        }
    }
}

/// Per-entity audio lip-sync analysis window published non-blockingly by `"backlot-audio-mix"`.
#[derive(Debug, Clone, PartialEq)]
pub struct LipsyncWindow {
    pub entity: EntityHandle,
    pub sample_rate: u32,
    pub rms: f32,
    pub samples_mono: Vec<f32>,
}

/// Instantaneous equal-power stereo panning, distance attenuation, and occlusion state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialMixParams {
    pub left_gain: f32,
    pub right_gain: f32,
    pub distance_m: f32,
    pub occluded: bool,
    pub lpf_alpha: f32,
}

/// Compute equal-power stereo gains, inverse-distance rolloff, and cross-interior MLO occlusion.
pub fn compute_spatial_pan_and_gain(
    listener: &ListenerPose,
    emitter_pos: [f32; 3],
    emitter_interior: u32,
    min_dist_m: f32,
    max_dist_m: f32,
    rolloff: f32,
    interior_occlusion_gain: f32,
) -> SpatialMixParams {
    let min_d = min_dist_m.max(0.25);
    let max_d = max_dist_m.max(min_d + 0.25);
    let dx = emitter_pos[0] - listener.position[0];
    let dy = emitter_pos[1] - listener.position[1];
    let dz = emitter_pos[2] - listener.position[2];
    let dist_sq = dx * dx + dy * dy + dz * dz;
    let dist = if dist_sq.is_finite() {
        dist_sq.sqrt()
    } else {
        max_d
    };

    let atten = if dist >= max_d {
        0.0
    } else if dist <= min_d {
        1.0
    } else {
        let r = rolloff.max(0.05);
        let inv = min_d / (min_d + r * (dist - min_d));
        let fade = 1.0 - ((dist - min_d) / (max_d - min_d)).powi(2);
        (inv * fade).clamp(0.0, 1.0)
    };

    let occluded = emitter_interior != listener.interior_id;
    let occ_gain = if occluded {
        interior_occlusion_gain.clamp(0.05, 1.0)
    } else {
        1.0
    };
    let lpf_alpha = if occluded { 0.22 } else { 1.0 };

    let pan = if dist > 1e-4 {
        let inv_d = dist.recip();
        let dir = [dx * inv_d, dy * inv_d, dz * inv_d];
        let dot_r =
            dir[0] * listener.right[0] + dir[1] * listener.right[1] + dir[2] * listener.right[2];
        dot_r.clamp(-1.0, 1.0)
    } else {
        0.0
    };

    // Equal-power constant-intensity stereo panning over angle theta in [0, pi/2].
    let theta = (pan + 1.0) * 0.5 * std::f32::consts::FRAC_PI_2;
    let total = (atten * occ_gain).clamp(0.0, 2.0);
    SpatialMixParams {
        left_gain: theta.cos() * total,
        right_gain: theta.sin() * total,
        distance_m: dist,
        occluded,
        lpf_alpha,
    }
}

/// Request to spawn an audio voice inside [`AudioMixer`].
#[derive(Debug, Clone)]
pub struct AudioPlayRequest {
    pub clip: AudioClipBuffer,
    pub bus: AudioBus,
    pub attachment: AudioAttachment,
    pub volume: f32,
    pub pitch: f32,
    pub looping: bool,
    pub min_distance_m: f32,
    pub max_distance_m: f32,
    pub interior_id: u32,
    pub enable_lipsync: bool,
    /// When `true`, starts the voice as a bounded ring-buffered PCM stream (e.g. live TTS) that
    /// survives brief chunk underruns until `finish_pcm_stream(voice_id)` or idle timeout.
    pub streaming: bool,
}

impl Default for AudioPlayRequest {
    fn default() -> Self {
        Self {
            clip: AudioClipBuffer {
                sample_rate: DEFAULT_OUTPUT_SAMPLE_RATE,
                samples_mono: Vec::new(),
            },
            bus: AudioBus::Sfx,
            attachment: AudioAttachment::NonSpatial,
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            min_distance_m: 1.5,
            max_distance_m: 45.0,
            interior_id: 0,
            enable_lipsync: false,
            streaming: false,
        }
    }
}

/// Mix summary emitted per [`AudioMixer::mix_stereo_frames`] render pass.
#[derive(Debug, Default, Clone)]
pub struct AudioMixStats {
    pub active_voices: usize,
    pub peak_abs: f32,
    pub voice_rms: BTreeMap<u64, f32>,
    pub lipsync_windows: Vec<(EntityHandle, Vec<f32>, u32)>,
}

#[derive(Debug, Clone)]
enum VoiceSource {
    Clip {
        sample_rate: u32,
        samples_mono: Vec<f32>,
        cursor_frames: f64,
    },
    Stream {
        sample_rate: u32,
        queue: VecDeque<f32>,
        max_samples: usize,
        /// Fractional read position in `[0.0, 1.0)` relative to `queue[0]`.
        frac_cursor: f64,
        /// True once `finish_pcm_stream(voice_id)` has been called; voice ends after draining queue.
        finished_input: bool,
        /// Accumulated continuous trailing underrun silence time (seconds).
        idle_underrun_sec: f32,
        /// Maximum continuous underrun silence before an unclosed stream is auto-reaped.
        idle_timeout_sec: f32,
    },
}

impl VoiceSource {
    fn new_stream(sample_rate: u32, initial_samples: Vec<f32>) -> Self {
        let max_samples = (sample_rate.max(1) as usize)
            .saturating_mul(STREAM_MAX_BUFFER_SEC)
            .max(1);
        let mut queue = VecDeque::with_capacity(initial_samples.len().min(max_samples).max(256));
        let start = initial_samples.len().saturating_sub(max_samples);
        for &s in &initial_samples[start..] {
            if s.is_finite() {
                queue.push_back(s);
            }
        }
        Self::Stream {
            sample_rate,
            queue,
            max_samples,
            frac_cursor: 0.0,
            finished_input: false,
            idle_underrun_sec: 0.0,
            idle_timeout_sec: STREAM_IDLE_TIMEOUT_SEC,
        }
    }

    fn promote_to_stream(&mut self) {
        if matches!(self, Self::Stream { .. }) {
            return;
        }
        let Self::Clip {
            sample_rate,
            samples_mono,
            cursor_frames,
        } = self
        else {
            return;
        };
        let sr = *sample_rate;
        let max_samples = (sr.max(1) as usize)
            .saturating_mul(STREAM_MAX_BUFFER_SEC)
            .max(1);
        let start_idx = (cursor_frames.max(0.0).floor() as usize).min(samples_mono.len());
        let frac = if start_idx < samples_mono.len() {
            cursor_frames.max(0.0).fract()
        } else {
            0.0
        };
        let remaining = &samples_mono[start_idx..];
        let keep_start = remaining.len().saturating_sub(max_samples);
        let mut queue = VecDeque::with_capacity(remaining.len().min(max_samples).max(256));
        for &s in &remaining[keep_start..] {
            if s.is_finite() {
                queue.push_back(s);
            }
        }
        *self = Self::Stream {
            sample_rate: sr,
            queue,
            max_samples,
            frac_cursor: if keep_start == 0 { frac } else { 0.0 },
            finished_input: false,
            idle_underrun_sec: 0.0,
            idle_timeout_sec: STREAM_IDLE_TIMEOUT_SEC,
        };
    }
}

#[derive(Debug, Clone)]
struct ActiveVoice {
    voice_id: u64,
    source: VoiceSource,
    bus: AudioBus,
    attachment: AudioAttachment,
    resolved_pos: [f32; 3],
    interior_id: u32,
    volume: f32,
    pitch: f32,
    looping: bool,
    min_distance_m: f32,
    max_distance_m: f32,
    enable_lipsync: bool,
    lpf_state: f32,
}

/// Deterministic software 3D stereo audio mixer with equal-power panning, interior LPF occlusion,
/// live entity/bone tracking, bounded streaming PCM TTS ingestion, and [`ContinuousFoleyBus`].
#[derive(Debug, Clone)]
pub struct AudioMixer {
    output_sample_rate: u32,
    next_voice_id: u64,
    listener: ListenerPose,
    bus_gains: BTreeMap<AudioBus, f32>,
    voices: Vec<ActiveVoice>,
    foley: ContinuousFoleyBus,
}

impl Default for AudioMixer {
    fn default() -> Self {
        Self::new(DEFAULT_OUTPUT_SAMPLE_RATE)
    }
}

impl AudioMixer {
    /// Construct a new [`AudioMixer`] targeting `output_sample_rate` Hz (clamped `>= 8000`).
    pub fn new(output_sample_rate: u32) -> Self {
        let sr = output_sample_rate.max(8_000);
        let mut bus_gains = BTreeMap::new();
        bus_gains.insert(AudioBus::Master, 1.0);
        bus_gains.insert(AudioBus::Voice, 1.0);
        bus_gains.insert(AudioBus::Sfx, 1.0);
        bus_gains.insert(AudioBus::Radio, 0.85);
        bus_gains.insert(AudioBus::Ambient, 0.75);
        Self {
            output_sample_rate: sr,
            next_voice_id: 1,
            listener: ListenerPose::default(),
            bus_gains,
            voices: Vec::new(),
            foley: ContinuousFoleyBus::new(sr),
        }
    }

    pub fn output_sample_rate(&self) -> u32 {
        self.output_sample_rate
    }

    pub fn listener(&self) -> &ListenerPose {
        &self.listener
    }

    pub fn active_voice_count(&self) -> usize {
        self.voices.len()
    }

    pub fn foley(&self) -> &ContinuousFoleyBus {
        &self.foley
    }

    pub fn foley_mut(&mut self) -> &mut ContinuousFoleyBus {
        &mut self.foley
    }

    pub fn set_foley_params(&mut self, params: VoiceParamUpdate) {
        self.foley.set_target_params(params);
    }

    pub fn attach_foley_bed(&mut self, kind: FoleyBedKind, clip: AudioClipBuffer) {
        self.foley.attach_bed(kind, clip);
    }

    pub fn clear_foley_bed(&mut self, kind: FoleyBedKind) {
        self.foley.clear_bed(kind);
    }

    pub fn has_any_foley_bed(&self) -> bool {
        self.foley.has_any_bed()
    }

    pub fn set_bus_gain(&mut self, bus: AudioBus, gain: f32) {
        let clean = if gain.is_finite() {
            gain.clamp(0.0, 2.0)
        } else {
            1.0
        };
        self.bus_gains.insert(bus, clean);
    }

    pub fn bus_gain(&self, bus: AudioBus) -> f32 {
        self.bus_gains.get(&bus).copied().unwrap_or(1.0)
    }

    /// Start playing `req`, returning its unique non-zero `voice_id`.
    pub fn play(&mut self, req: AudioPlayRequest) -> u64 {
        let voice_id = self.next_voice_id;
        self.next_voice_id = self.next_voice_id.saturating_add(1).max(1);
        self.play_with_id(voice_id, req)
    }

    /// Start playing `req` using a caller-assigned non-zero `voice_id`.
    pub fn play_with_id(&mut self, voice_id: u64, req: AudioPlayRequest) -> u64 {
        let id = voice_id.max(1);
        if id >= self.next_voice_id {
            self.next_voice_id = id.saturating_add(1).max(1);
        }
        if self.voices.len() >= MAX_ACTIVE_VOICES {
            if let Some(evict_idx) = self
                .voices
                .iter()
                .position(|v| v.bus != AudioBus::Voice)
                .or(Some(0))
            {
                self.voices.remove(evict_idx);
            }
        }
        let initial_pos = match req.attachment {
            AudioAttachment::WorldPosition(p) => p,
            AudioAttachment::Entity { offset, .. } => offset,
            AudioAttachment::NonSpatial => [0.0; 3],
        };
        let source = if req.streaming {
            VoiceSource::new_stream(req.clip.sample_rate, req.clip.samples_mono)
        } else {
            VoiceSource::Clip {
                sample_rate: req.clip.sample_rate,
                samples_mono: req.clip.samples_mono,
                cursor_frames: 0.0,
            }
        };
        self.voices.push(ActiveVoice {
            voice_id: id,
            source,
            bus: req.bus,
            attachment: req.attachment,
            resolved_pos: initial_pos,
            interior_id: req.interior_id,
            volume: if req.volume.is_finite() {
                req.volume.clamp(0.0, 4.0)
            } else {
                1.0
            },
            pitch: if req.pitch.is_finite() {
                req.pitch.clamp(0.25, 4.0)
            } else {
                1.0
            },
            looping: req.looping,
            min_distance_m: req.min_distance_m.max(0.25),
            max_distance_m: req.max_distance_m.max(req.min_distance_m + 0.25),
            enable_lipsync: req.enable_lipsync,
            lpf_state: 0.0,
        });
        id
    }

    /// Append live mono PCM samples (for streaming TTS dialogue) to an active `voice_id`.
    ///
    /// Uses a bounded `VecDeque` ring (capped at [`STREAM_MAX_BUFFER_SEC`] seconds) that drains
    /// consumed samples every mix step so RAM stays strictly O(1).
    pub fn push_pcm_stream(&mut self, voice_id: u64, samples_mono: &[f32]) -> bool {
        let Some(voice) = self.voices.iter_mut().find(|v| v.voice_id == voice_id) else {
            return false;
        };
        voice.source.promote_to_stream();
        let VoiceSource::Stream {
            queue,
            max_samples,
            frac_cursor,
            finished_input,
            idle_underrun_sec,
            ..
        } = &mut voice.source
        else {
            return false;
        };
        if *finished_input {
            return false;
        }
        let mut pushed_any = false;
        for &s in samples_mono {
            if !s.is_finite() {
                continue;
            }
            if queue.len() >= *max_samples {
                queue.pop_front();
                *frac_cursor = 0.0;
            }
            queue.push_back(s);
            pushed_any = true;
        }
        if pushed_any {
            *idle_underrun_sec = 0.0;
        }
        true
    }

    /// Mark an active streaming PCM voice as finished so it stops cleanly once its queued
    /// samples finish playing.
    pub fn finish_pcm_stream(&mut self, voice_id: u64) -> bool {
        let Some(voice) = self.voices.iter_mut().find(|v| v.voice_id == voice_id) else {
            return false;
        };
        if let VoiceSource::Stream { finished_input, .. } = &mut voice.source {
            *finished_input = true;
        }
        true
    }

    /// Override the continuous underrun idle timeout (seconds) for an active streaming voice.
    pub fn set_stream_idle_timeout(&mut self, voice_id: u64, timeout_sec: f32) -> bool {
        let Some(voice) = self.voices.iter_mut().find(|v| v.voice_id == voice_id) else {
            return false;
        };
        if let VoiceSource::Stream {
            idle_timeout_sec, ..
        } = &mut voice.source
        {
            *idle_timeout_sec = if timeout_sec.is_finite() {
                timeout_sec.clamp(0.05, 120.0)
            } else {
                STREAM_IDLE_TIMEOUT_SEC
            };
            true
        } else {
            false
        }
    }

    /// Query the number of currently buffered unplayed samples for a streaming voice.
    pub fn streaming_buffered_samples(&self, voice_id: u64) -> Option<usize> {
        let voice = self.voices.iter().find(|v| v.voice_id == voice_id)?;
        match &voice.source {
            VoiceSource::Stream { queue, .. } => Some(queue.len()),
            VoiceSource::Clip { .. } => None,
        }
    }

    /// Stop an active voice immediately.
    pub fn stop(&mut self, voice_id: u64) -> bool {
        let prev = self.voices.len();
        self.voices.retain(|v| v.voice_id != voice_id);
        self.voices.len() < prev
    }

    /// Stop all currently active voices.
    pub fn stop_all(&mut self) {
        self.voices.clear();
    }

    /// Synchronize listener pose and all entity/bone-attached voice transforms from a compact
    /// [`AudioWorldUpdate`] with zero heap allocations.
    pub fn sync_world_update(&mut self, update: &AudioWorldUpdate) {
        self.listener = update.listener;
        self.voices.retain_mut(|voice| {
            if let AudioAttachment::Entity {
                handle,
                bone_id,
                offset,
            } = voice.attachment
            {
                let Some(entity) = update.entities.iter().find(|e| e.handle == handle) else {
                    return false;
                };
                voice.interior_id = entity.interior_id;
                let base_pos = bone_id
                    .and_then(|bid| {
                        update
                            .bones
                            .iter()
                            .find(|(h, id, _)| *h == handle && *id == bid)
                            .map(|(_, _, pos)| *pos)
                    })
                    .unwrap_or(entity.position);
                voice.resolved_pos = [
                    base_pos[0] + offset[0],
                    base_pos[1] + offset[1],
                    base_pos[2] + offset[2],
                ];
            }
            true
        });
    }

    /// Synchronize listener pose and all entity/bone-attached voice transforms from [`WorldSnapshot`].
    pub fn sync_world(&mut self, world: &WorldSnapshot) {
        self.listener = AudioWorldUpdate::listener_from_world(world);
        self.voices.retain_mut(|voice| {
            if let AudioAttachment::Entity {
                handle,
                bone_id,
                offset,
            } = voice.attachment
            {
                let Some(actor) = world.actors.iter().find(|a| a.handle == handle) else {
                    return false;
                };
                voice.interior_id = actor.interior_id;
                let base_pos = bone_id
                    .and_then(|bid| {
                        let start = actor.bone_slice.0 as usize;
                        let end = start
                            .saturating_add(usize::from(actor.bone_slice.1))
                            .min(world.bones.len());
                        world
                            .bones
                            .get(start..end)?
                            .iter()
                            .find(|(id, _)| *id == bid)
                            .map(|(_, tr)| tr.position)
                    })
                    .unwrap_or(actor.root.position);
                voice.resolved_pos = [
                    base_pos[0] + offset[0],
                    base_pos[1] + offset[1],
                    base_pos[2] + offset[2],
                ];
            }
            true
        });
    }

    #[inline]
    fn resolve_spatial_mix(&self, voice: &ActiveVoice, listener: &ListenerPose) -> SpatialMixParams {
        match voice.attachment {
            AudioAttachment::NonSpatial => SpatialMixParams {
                left_gain: std::f32::consts::FRAC_1_SQRT_2,
                right_gain: std::f32::consts::FRAC_1_SQRT_2,
                distance_m: 0.0,
                occluded: false,
                lpf_alpha: 1.0,
            },
            AudioAttachment::WorldPosition(_) | AudioAttachment::Entity { .. } => {
                compute_spatial_pan_and_gain(
                    listener,
                    voice.resolved_pos,
                    voice.interior_id,
                    voice.min_distance_m,
                    voice.max_distance_m,
                    1.0,
                    0.35,
                )
            }
        }
    }

    fn mix_single_voice(
        voice: &mut ActiveVoice,
        frames: usize,
        out_sr_u32: u32,
        gain_scale: f32,
        mix: SpatialMixParams,
        out_interleaved: &mut [f32],
        mut lipsync_buf: Option<&mut Vec<f32>>,
    ) -> (bool, f32, usize) {
        let out_sr = f64::from(out_sr_u32);
        let mut finished = false;
        let mut sum_sq = 0.0f32;
        let mut rendered = 0usize;

        match &mut voice.source {
            VoiceSource::Clip {
                sample_rate,
                samples_mono,
                cursor_frames,
            } => {
                if samples_mono.is_empty() || *sample_rate == 0 {
                    return (true, 0.0, 0);
                }
                let step = (f64::from(*sample_rate) * f64::from(voice.pitch)) / out_sr;
                let len = samples_mono.len();
                for f in 0..frames {
                    let mut pos = *cursor_frames;
                    if pos >= len as f64 {
                        if voice.looping {
                            pos %= len as f64;
                            *cursor_frames = pos;
                        } else {
                            finished = true;
                            break;
                        }
                    }
                    let i0 = (pos.floor() as usize).min(len - 1);
                    let frac = (pos - i0 as f64) as f32;
                    let s0 = samples_mono[i0];
                    let s1 = if i0 + 1 < len {
                        samples_mono[i0 + 1]
                    } else if voice.looping {
                        samples_mono[0]
                    } else {
                        s0
                    };
                    let raw = s0 + (s1 - s0) * frac;
                    voice.lpf_state += mix.lpf_alpha * (raw - voice.lpf_state);
                    let sample = voice.lpf_state * gain_scale;

                    out_interleaved[f * 2] += sample * mix.left_gain;
                    out_interleaved[f * 2 + 1] += sample * mix.right_gain;
                    sum_sq += sample * sample;
                    rendered += 1;
                    if let Some(ref mut lb) = lipsync_buf {
                        lb.push(raw);
                    }
                    *cursor_frames += step;
                }
            }
            VoiceSource::Stream {
                sample_rate,
                queue,
                frac_cursor,
                finished_input,
                idle_underrun_sec,
                idle_timeout_sec,
                ..
            } => {
                if *sample_rate == 0 {
                    return (true, 0.0, 0);
                }
                let step = (f64::from(*sample_rate) * f64::from(voice.pitch)) / out_sr;
                let mut had_audio_sample = false;
                let mut trailing_underrun_frames = 0usize;

                for f in 0..frames {
                    let consume = frac_cursor.floor() as usize;
                    if consume > 0 {
                        let to_drain = consume.min(queue.len());
                        for _ in 0..to_drain {
                            queue.pop_front();
                        }
                        *frac_cursor -= to_drain as f64;
                    }

                    if queue.is_empty() {
                        *frac_cursor = 0.0;
                        if *finished_input {
                            finished = true;
                            break;
                        }
                        // Open stream brief underrun: emit smooth silence without killing voice.
                        voice.lpf_state += mix.lpf_alpha * (0.0 - voice.lpf_state);
                        let sample = voice.lpf_state * gain_scale;
                        out_interleaved[f * 2] += sample * mix.left_gain;
                        out_interleaved[f * 2 + 1] += sample * mix.right_gain;
                        if let Some(ref mut lb) = lipsync_buf {
                            lb.push(0.0);
                        }
                        trailing_underrun_frames += 1;
                        continue;
                    }

                    had_audio_sample = true;
                    trailing_underrun_frames = 0;
                    let s0 = queue[0];
                    let s1 = queue.get(1).copied().unwrap_or(s0);
                    let raw = s0 + (s1 - s0) * (*frac_cursor as f32);
                    voice.lpf_state += mix.lpf_alpha * (raw - voice.lpf_state);
                    let sample = voice.lpf_state * gain_scale;

                    out_interleaved[f * 2] += sample * mix.left_gain;
                    out_interleaved[f * 2 + 1] += sample * mix.right_gain;
                    sum_sq += sample * sample;
                    rendered += 1;
                    if let Some(ref mut lb) = lipsync_buf {
                        lb.push(raw);
                    }
                    *frac_cursor += step;
                }

                // Drain consumed whole samples immediately so memory stays O(1) after every pass.
                let consume = frac_cursor.floor() as usize;
                if consume > 0 {
                    let to_drain = consume.min(queue.len());
                    for _ in 0..to_drain {
                        queue.pop_front();
                    }
                    *frac_cursor -= to_drain as f64;
                }
                if queue.is_empty() {
                    *frac_cursor = 0.0;
                    if *finished_input {
                        finished = true;
                    }
                }

                if trailing_underrun_frames > 0 && !finished {
                    if had_audio_sample {
                        *idle_underrun_sec = 0.0;
                    }
                    *idle_underrun_sec += trailing_underrun_frames as f32 / out_sr_u32 as f32;
                    if *idle_underrun_sec >= *idle_timeout_sec {
                        finished = true;
                    }
                } else if had_audio_sample {
                    *idle_underrun_sec = 0.0;
                }
            }
        }

        let rms = if rendered > 0 {
            (sum_sq / rendered as f32).sqrt()
        } else {
            0.0
        };
        (finished, rms, rendered)
    }

    /// Mix `num_frames` interleaved stereo `[L, R, ...]` samples into `out_interleaved`.
    pub fn mix_stereo_frames(
        &mut self,
        num_frames: usize,
        out_interleaved: &mut [f32],
    ) -> AudioMixStats {
        let frames = num_frames.min(out_interleaved.len() / 2);
        out_interleaved[..(frames * 2)].fill(0.0);
        if frames == 0 {
            return AudioMixStats::default();
        }

        let master = self.bus_gain(AudioBus::Master);
        let listener = self.listener;
        let out_sr_u32 = self.output_sample_rate;
        let mut stats = AudioMixStats::default();
        let mut finished = BTreeSet::new();

        for idx in 0..self.voices.len() {
            let bus_gain = self
                .bus_gains
                .get(&self.voices[idx].bus)
                .copied()
                .unwrap_or(1.0);
            let mix = self.resolve_spatial_mix(&self.voices[idx], &listener);
            let gain_scale = master * bus_gain * self.voices[idx].volume;
            let voice = &mut self.voices[idx];
            let mut lipsync_buf = if voice.enable_lipsync {
                Some(Vec::with_capacity(frames))
            } else {
                None
            };

            let (is_done, rms, rendered) = Self::mix_single_voice(
                voice,
                frames,
                out_sr_u32,
                gain_scale,
                mix,
                out_interleaved,
                lipsync_buf.as_mut(),
            );
            if is_done {
                finished.insert(voice.voice_id);
            }
            if rendered > 0 {
                stats.voice_rms.insert(voice.voice_id, rms);
            }
            if let Some(lb) = lipsync_buf {
                if !lb.is_empty() {
                    if let AudioAttachment::Entity { handle, .. } = voice.attachment {
                        stats.lipsync_windows.push((handle, lb, out_sr_u32));
                    }
                }
            }
        }

        if !finished.is_empty() {
            self.voices.retain(|v| !finished.contains(&v.voice_id));
        }

        if self.foley.is_active() {
            let foley_gain = master * self.bus_gain(AudioBus::Sfx) * std::f32::consts::FRAC_1_SQRT_2;
            self.foley
                .mix_foley_into_stereo(&mut out_interleaved[..(frames * 2)], foley_gain, foley_gain);
        }

        let mut peak = 0.0f32;
        for sample in &mut out_interleaved[..(frames * 2)] {
            // Soft tanh limiter avoids harsh digital clipping when voices overlap.
            let limited = sample.tanh();
            *sample = limited;
            peak = peak.max(limited.abs());
        }
        stats.active_voices = self.voices.len();
        stats.peak_abs = peak;
        stats
    }

    /// Real-time allocation-minimal mix pass for `"backlot-audio-mix"`, reusing `lipsync_slot`
    /// capacities in-place so steady-state live rendering allocates zero heap memory.
    pub fn mix_stereo_frames_into_windows(
        &mut self,
        num_frames: usize,
        out_interleaved: &mut [f32],
        lipsync_slot: &mut Vec<LipsyncWindow>,
    ) -> f32 {
        let frames = num_frames.min(out_interleaved.len() / 2);
        out_interleaved[..(frames * 2)].fill(0.0);
        let mut active_window_count = 0usize;
        if frames == 0 {
            lipsync_slot.clear();
            return 0.0;
        }

        let master = self.bus_gain(AudioBus::Master);
        let listener = self.listener;
        let out_sr_u32 = self.output_sample_rate;

        let mut finished_flags = [false; MAX_ACTIVE_VOICES];
        let mut any_finished = false;
        let voice_count = self.voices.len();

        for idx in 0..voice_count {
            let bus_gain = self
                .bus_gains
                .get(&self.voices[idx].bus)
                .copied()
                .unwrap_or(1.0);
            let mix = self.resolve_spatial_mix(&self.voices[idx], &listener);
            let gain_scale = master * bus_gain * self.voices[idx].volume;
            let voice = &mut self.voices[idx];

            let entity_for_lipsync = if voice.enable_lipsync {
                match voice.attachment {
                    AudioAttachment::Entity { handle, .. } => Some(handle),
                    _ => None,
                }
            } else {
                None
            };

            let (is_done, rms, _rendered) = if let Some(entity) = entity_for_lipsync {
                if active_window_count == lipsync_slot.len() {
                    lipsync_slot.push(LipsyncWindow {
                        entity,
                        sample_rate: out_sr_u32,
                        rms: 0.0,
                        samples_mono: Vec::with_capacity(frames),
                    });
                }
                let win = &mut lipsync_slot[active_window_count];
                win.entity = entity;
                win.sample_rate = out_sr_u32;
                win.samples_mono.clear();
                let res = Self::mix_single_voice(
                    voice,
                    frames,
                    out_sr_u32,
                    gain_scale,
                    mix,
                    out_interleaved,
                    Some(&mut win.samples_mono),
                );
                win.rms = res.1;
                if !win.samples_mono.is_empty() {
                    active_window_count += 1;
                }
                res
            } else {
                Self::mix_single_voice(
                    voice,
                    frames,
                    out_sr_u32,
                    gain_scale,
                    mix,
                    out_interleaved,
                    None,
                )
            };

            if is_done {
                if idx < finished_flags.len() {
                    finished_flags[idx] = true;
                }
                any_finished = true;
            }
            let _ = rms;
        }

        // Keep allocated buffers in `lipsync_slot` up to `active_window_count` (do not drop inner capacities unnecessarily).
        lipsync_slot.truncate(active_window_count);

        if any_finished {
            let mut idx = 0usize;
            self.voices.retain(|_| {
                let keep = idx >= finished_flags.len() || !finished_flags[idx];
                idx += 1;
                keep
            });
        }

        if self.foley.is_active() {
            let foley_gain = master * self.bus_gain(AudioBus::Sfx) * std::f32::consts::FRAC_1_SQRT_2;
            self.foley
                .mix_foley_into_stereo(&mut out_interleaved[..(frames * 2)], foley_gain, foley_gain);
        }

        let mut peak = 0.0f32;
        for sample in &mut out_interleaved[..(frames * 2)] {
            let limited = sample.tanh();
            *sample = limited;
            peak = peak.max(limited.abs());
        }
        peak
    }
}

/// Lock-free disjoint-slot triple buffer for non-blocking lipsync window transfer from
/// `"backlot-audio-mix"` to the script fiber.
#[derive(Debug)]
struct LipsyncTripleBuffer {
    slots: [Mutex<Vec<LipsyncWindow>>; 3],
    ready: AtomicU8,
}

impl LipsyncTripleBuffer {
    fn new_pair() -> (LipsyncPublisher, LipsyncConsumer) {
        let inner = Arc::new(Self {
            slots: [
                Mutex::new(Vec::with_capacity(8)),
                Mutex::new(Vec::with_capacity(8)),
                Mutex::new(Vec::with_capacity(8)),
            ],
            ready: AtomicU8::new(1), // write=0, ready=1, read=2
        });
        (
            LipsyncPublisher {
                inner: Arc::clone(&inner),
                write_idx: 0,
                last_published_nonempty: false,
            },
            LipsyncConsumer { inner, read_idx: 2 },
        )
    }
}

struct LipsyncPublisher {
    inner: Arc<LipsyncTripleBuffer>,
    write_idx: u8,
    last_published_nonempty: bool,
}

impl LipsyncPublisher {
    /// Populate the publisher's exclusive slot in-place and atomically publish it when speaking
    /// or transitioning to silence. Never blocks on the consumer.
    fn write_and_publish<F>(&mut self, populate: F)
    where
        F: FnOnce(&mut Vec<LipsyncWindow>),
    {
        let nonempty = {
            let slot = &self.inner.slots[self.write_idx as usize];
            let mut guard = match slot.try_lock() {
                Ok(g) => g,
                Err(TryLockError::Poisoned(p)) => p.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            populate(&mut guard);
            !guard.is_empty()
        };
        if nonempty || self.last_published_nonempty {
            let prev = self
                .inner
                .ready
                .swap(self.write_idx | TRIPLE_FRESH_BIT, Ordering::AcqRel);
            self.write_idx = prev & TRIPLE_INDEX_MASK;
            self.last_published_nonempty = nonempty;
        }
    }
}

#[derive(Debug)]
struct LipsyncConsumer {
    inner: Arc<LipsyncTripleBuffer>,
    read_idx: u8,
}

impl LipsyncConsumer {
    fn poll_into(&mut self, out: &mut Vec<LipsyncWindow>) -> bool {
        let cur = self.inner.ready.load(Ordering::Acquire);
        if (cur & TRIPLE_FRESH_BIT) == 0 {
            return false;
        }
        let prev = self.inner.ready.swap(self.read_idx, Ordering::AcqRel);
        self.read_idx = prev & TRIPLE_INDEX_MASK;

        let slot = &self.inner.slots[self.read_idx as usize];
        let guard = match slot.try_lock() {
            Ok(g) => g,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return false,
        };
        out.clear();
        out.extend(guard.iter().cloned());
        true
    }
}

enum AudioControlMsg {
    Play {
        voice_id: u64,
        req: AudioPlayRequest,
    },
    PushStream {
        voice_id: u64,
        samples: Vec<f32>,
    },
    FinishStream {
        voice_id: u64,
    },
    Stop {
        voice_id: u64,
    },
    StopAll,
    SetBusGain {
        bus: AudioBus,
        gain: f32,
    },
    SetFoleyParams {
        params: VoiceParamUpdate,
    },
    AttachFoleyBed {
        kind: FoleyBedKind,
        clip: AudioClipBuffer,
    },
    ClearFoleyBed {
        kind: FoleyBedKind,
    },
    SyncWorldUpdate {
        update: AudioWorldUpdate,
    },
    RenderOffline {
        num_frames: usize,
        reply: mpsc::SyncSender<(Vec<f32>, AudioMixStats)>,
    },
    Shutdown,
}

fn backend_kind_to_u8(kind: OutputBackendKind) -> u8 {
    match kind {
        OutputBackendKind::Offline => 0,
        OutputBackendKind::WasapiShared => 1,
        OutputBackendKind::Null => 2,
    }
}

fn u8_to_backend_kind(raw: u8) -> OutputBackendKind {
    match raw {
        1 => OutputBackendKind::WasapiShared,
        2 => OutputBackendKind::Null,
        _ => OutputBackendKind::Offline,
    }
}

fn foley_bed_bit(kind: FoleyBedKind) -> u8 {
    match kind {
        FoleyBedKind::Breath => 1 << 0,
        FoleyBedKind::Whisper => 1 << 1,
        FoleyBedKind::Friction => 1 << 2,
    }
}

struct WorkerSharedState {
    active_voices: AtomicUsize,
    pending_plays: AtomicUsize,
    mixed_frames_total: AtomicU64,
    device_fallback_count: AtomicU64,
    backend_kind: AtomicU8,
    output_sample_rate: AtomicUsize,
    attached_foley_bed_mask: AtomicU8,
    shutdown: AtomicBool,
}

impl WorkerSharedState {
    fn new(sample_rate: u32, kind: OutputBackendKind) -> Self {
        Self {
            active_voices: AtomicUsize::new(0),
            pending_plays: AtomicUsize::new(0),
            mixed_frames_total: AtomicU64::new(0),
            device_fallback_count: AtomicU64::new(0),
            backend_kind: AtomicU8::new(backend_kind_to_u8(kind)),
            output_sample_rate: AtomicUsize::new(sample_rate.max(8_000) as usize),
            attached_foley_bed_mask: AtomicU8::new(0),
            shutdown: AtomicBool::new(false),
        }
    }
}

fn handle_control_msg(
    msg: AudioControlMsg,
    mixer: &mut AudioMixer,
    shared: &WorkerSharedState,
    lipsync_pub: &mut LipsyncPublisher,
) -> bool {
    match msg {
        AudioControlMsg::Play { voice_id, req } => {
            let _ = mixer.play_with_id(voice_id, req);
            shared
                .active_voices
                .store(mixer.active_voice_count(), Ordering::Release);
            shared.pending_plays.fetch_sub(1, Ordering::AcqRel);
        }
        AudioControlMsg::PushStream { voice_id, samples } => {
            let _ = mixer.push_pcm_stream(voice_id, &samples);
        }
        AudioControlMsg::FinishStream { voice_id } => {
            let _ = mixer.finish_pcm_stream(voice_id);
        }
        AudioControlMsg::Stop { voice_id } => {
            let _ = mixer.stop(voice_id);
            shared
                .active_voices
                .store(mixer.active_voice_count(), Ordering::Release);
        }
        AudioControlMsg::StopAll => {
            mixer.stop_all();
            shared.active_voices.store(0, Ordering::Release);
        }
        AudioControlMsg::SetBusGain { bus, gain } => {
            mixer.set_bus_gain(bus, gain);
        }
        AudioControlMsg::SetFoleyParams { params } => {
            mixer.set_foley_params(params);
        }
        AudioControlMsg::AttachFoleyBed { kind, clip } => {
            mixer.attach_foley_bed(kind, clip);
        }
        AudioControlMsg::ClearFoleyBed { kind } => {
            mixer.clear_foley_bed(kind);
        }
        AudioControlMsg::SyncWorldUpdate { update } => {
            mixer.sync_world_update(&update);
            shared
                .active_voices
                .store(mixer.active_voice_count(), Ordering::Release);
        }
        AudioControlMsg::RenderOffline { num_frames, reply } => {
            let mut buf = vec![0.0f32; num_frames.saturating_mul(2)];
            let stats = mixer.mix_stereo_frames(num_frames, &mut buf);
            shared
                .active_voices
                .store(mixer.active_voice_count(), Ordering::Release);
            shared
                .mixed_frames_total
                .fetch_add(num_frames as u64, Ordering::Relaxed);
            lipsync_pub.write_and_publish(|slot| {
                slot.clear();
                for (entity, samples_mono, sample_rate) in &stats.lipsync_windows {
                    let rms = if samples_mono.is_empty() {
                        0.0
                    } else {
                        let sum_sq: f32 = samples_mono.iter().map(|s| s * s).sum();
                        (sum_sq / samples_mono.len() as f32).sqrt()
                    };
                    slot.push(LipsyncWindow {
                        entity: *entity,
                        sample_rate: *sample_rate,
                        rms,
                        samples_mono: samples_mono.clone(),
                    });
                }
            });
            let _ = reply.send((buf, stats));
        }
        AudioControlMsg::Shutdown => return false,
    }
    true
}

fn run_live_mix_loop(
    rx: mpsc::Receiver<AudioControlMsg>,
    shared: Arc<WorkerSharedState>,
    mut lipsync_pub: LipsyncPublisher,
    mut sink: Box<dyn AudioOutputSink>,
) {
    let negotiated_sr = sink.config().sample_rate.max(8_000);
    shared
        .output_sample_rate
        .store(negotiated_sr as usize, Ordering::Release);
    shared
        .backend_kind
        .store(backend_kind_to_u8(sink.backend_kind()), Ordering::Release);

    let mut mixer = AudioMixer::new(negotiated_sr);
    let max_chunk_frames = ((negotiated_sr as usize) / 50).max(256); // <= 20 ms chunks
    let mut mix_buf = vec![0.0f32; max_chunk_frames * 2];

    while !shared.shutdown.load(Ordering::Acquire) {
        // Non-blocking drain of all pending control messages.
        loop {
            match rx.try_recv() {
                Ok(msg) => {
                    if !handle_control_msg(msg, &mut mixer, &shared, &mut lipsync_pub) {
                        return;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }

        let avail = match sink.available_frames() {
            Ok(frames) => frames,
            Err(_) => {
                shared.device_fallback_count.fetch_add(1, Ordering::Relaxed);
                sink = Box::new(NullAudioSink::new(mixer.output_sample_rate()));
                shared
                    .backend_kind
                    .store(backend_kind_to_u8(OutputBackendKind::Null), Ordering::Release);
                sink.available_frames().unwrap_or(0)
            }
        };

        let frames = avail.min(max_chunk_frames);
        if frames > 0 {
            let needed_samples = frames * 2;
            if mix_buf.len() < needed_samples {
                mix_buf.resize(needed_samples, 0.0);
            }
            lipsync_pub.write_and_publish(|slot| {
                let _peak = mixer.mix_stereo_frames_into_windows(
                    frames,
                    &mut mix_buf[..needed_samples],
                    slot,
                );
            });
            shared
                .active_voices
                .store(mixer.active_voice_count(), Ordering::Release);
            shared
                .mixed_frames_total
                .fetch_add(frames as u64, Ordering::Relaxed);

            if sink.write_stereo_f32(&mix_buf[..needed_samples]).is_err() {
                shared.device_fallback_count.fetch_add(1, Ordering::Relaxed);
                sink = Box::new(NullAudioSink::new(mixer.output_sample_rate()));
                shared
                    .backend_kind
                    .store(backend_kind_to_u8(OutputBackendKind::Null), Ordering::Release);
            }
        }

        sink.wait_for_period(10);
    }
}

/// Off-thread 3D spatial audio engine owning an [`AudioMixer`] on `"backlot-audio-mix"`.
///
/// Supports both:
/// - **Live hardware-paced mode** ([`Self::new_live`], [`Self::with_sink`]): drives Windows WASAPI
///   shared-mode output (with automatic graceful fallback to [`NullAudioSink`]) on a ~10 ms loop
///   while publishing lipsync windows non-blockingly via [`Self::drain_latest_lipsync_windows`].
/// - **Deterministic offline mode** ([`Self::new`], [`Self::new_offline`]): steps deterministically
///   via [`Self::render_offline_frames`] without opening OS audio devices.
pub struct AudioEngine {
    tx: mpsc::SyncSender<AudioControlMsg>,
    next_voice_id: AtomicU64,
    shared: Arc<WorkerSharedState>,
    lipsync_consumer: Mutex<LipsyncConsumer>,
    /// Caller-side only tracking of entity-attached voices so `sync_world(&WorldSnapshot)` builds
    /// a minimal `AudioWorldUpdate` without cloning `WorldSnapshot` or contending with the mix thread.
    tracked_entity_voices: Mutex<Vec<(u64, EntityHandle, Option<u16>)>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl std::fmt::Debug for AudioEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioEngine")
            .field("backend", &self.output_backend())
            .field("output_sample_rate", &self.output_sample_rate())
            .field("active_voices", &self.active_voice_count())
            .field("mixed_frames_total", &self.mixed_frames_total())
            .field("device_fallback_count", &self.device_fallback_count())
            .finish()
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new(DEFAULT_OUTPUT_SAMPLE_RATE)
    }
}

impl AudioEngine {
    /// Launch a background `"backlot-audio-mix"` thread in deterministic offline mode without
    /// opening live OS audio devices.
    pub fn new(output_sample_rate: u32) -> Self {
        Self::new_offline(output_sample_rate)
    }

    /// Launch a deterministic manual-step offline `"backlot-audio-mix"` thread (ideal for headless
    /// tests and deterministic simulation playback).
    pub fn new_offline(output_sample_rate: u32) -> Self {
        let sr = output_sample_rate.max(8_000);
        let (tx, rx) = mpsc::sync_channel::<AudioControlMsg>(CONTROL_CHANNEL_CAPACITY);
        let shared = Arc::new(WorkerSharedState::new(sr, OutputBackendKind::Offline));
        let (mut lipsync_pub, lipsync_consumer) = LipsyncTripleBuffer::new_pair();
        let shared_ref = Arc::clone(&shared);
        let builder = thread::Builder::new().name("backlot-audio-mix".into());
        let handle = builder
            .spawn(move || {
                let mut mixer = AudioMixer::new(sr);
                while let Ok(msg) = rx.recv() {
                    if !handle_control_msg(msg, &mut mixer, &shared_ref, &mut lipsync_pub) {
                        break;
                    }
                    if shared_ref.shutdown.load(Ordering::Acquire) {
                        break;
                    }
                }
            })
            .ok();

        Self {
            tx,
            next_voice_id: AtomicU64::new(1),
            shared,
            lipsync_consumer: Mutex::new(lipsync_consumer),
            tracked_entity_voices: Mutex::new(Vec::new()),
            worker: handle,
        }
    }

    /// Launch `"backlot-audio-mix"` in real-time ~10 ms hardware-paced live output mode,
    /// opening Windows WASAPI shared-mode output and falling back gracefully to [`NullAudioSink`]
    /// on headless CI, audio-less VMs, non-Windows targets, or mid-stream device loss.
    pub fn new_live(preferred_sample_rate: u32) -> Self {
        let sr = preferred_sample_rate.max(8_000);
        let (tx, rx) = mpsc::sync_channel::<AudioControlMsg>(CONTROL_CHANNEL_CAPACITY);
        let shared = Arc::new(WorkerSharedState::new(sr, OutputBackendKind::Null));
        let (lipsync_pub, lipsync_consumer) = LipsyncTripleBuffer::new_pair();
        let shared_ref = Arc::clone(&shared);
        let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);
        let builder = thread::Builder::new().name("backlot-audio-mix".into());
        let handle = builder
            .spawn(move || {
                let sink = open_live_or_null_sink(sr);
                shared_ref
                    .output_sample_rate
                    .store(sink.config().sample_rate.max(8_000) as usize, Ordering::Release);
                shared_ref
                    .backend_kind
                    .store(backend_kind_to_u8(sink.backend_kind()), Ordering::Release);
                let _ = ready_tx.send(());
                run_live_mix_loop(rx, shared_ref, lipsync_pub, sink);
            })
            .ok();
        let _ = ready_rx.recv();

        Self {
            tx,
            next_voice_id: AtomicU64::new(1),
            shared,
            lipsync_consumer: Mutex::new(lipsync_consumer),
            tracked_entity_voices: Mutex::new(Vec::new()),
            worker: handle,
        }
    }

    /// Launch `"backlot-audio-mix"` in real-time paced mode driving a caller-supplied
    /// [`AudioOutputSink`] (e.g. [`NullAudioSink`] or a device-loss test harness).
    pub fn with_sink(sink: Box<dyn AudioOutputSink>) -> Self {
        let sr = sink.config().sample_rate.max(8_000);
        let kind = sink.backend_kind();
        let (tx, rx) = mpsc::sync_channel::<AudioControlMsg>(CONTROL_CHANNEL_CAPACITY);
        let shared = Arc::new(WorkerSharedState::new(sr, kind));
        let (lipsync_pub, lipsync_consumer) = LipsyncTripleBuffer::new_pair();
        let shared_ref = Arc::clone(&shared);
        let builder = thread::Builder::new().name("backlot-audio-mix".into());
        let handle = builder
            .spawn(move || {
                run_live_mix_loop(rx, shared_ref, lipsync_pub, sink);
            })
            .ok();

        Self {
            tx,
            next_voice_id: AtomicU64::new(1),
            shared,
            lipsync_consumer: Mutex::new(lipsync_consumer),
            tracked_entity_voices: Mutex::new(Vec::new()),
            worker: handle,
        }
    }

    pub fn output_sample_rate(&self) -> u32 {
        self.shared.output_sample_rate.load(Ordering::Acquire) as u32
    }

    pub fn output_backend(&self) -> OutputBackendKind {
        u8_to_backend_kind(self.shared.backend_kind.load(Ordering::Acquire))
    }

    pub fn is_live_output(&self) -> bool {
        self.output_backend() != OutputBackendKind::Offline
    }

    pub fn mixed_frames_total(&self) -> u64 {
        self.shared.mixed_frames_total.load(Ordering::Relaxed)
    }

    pub fn device_fallback_count(&self) -> u64 {
        self.shared.device_fallback_count.load(Ordering::Relaxed)
    }

    pub fn active_voice_count(&self) -> usize {
        self.shared.active_voices.load(Ordering::Acquire)
            + self.shared.pending_plays.load(Ordering::Acquire)
    }

    pub fn has_active_voices(&self) -> bool {
        self.active_voice_count() > 0
    }

    /// Queue a voice playback request non-blockingly and return its assigned non-zero `voice_id`.
    /// Never blocks the caller/script fiber.
    pub fn play(&self, req: AudioPlayRequest) -> u64 {
        let voice_id = self.next_voice_id.fetch_add(1, Ordering::Relaxed).max(1);
        let entity_attachment = match req.attachment {
            AudioAttachment::Entity {
                handle, bone_id, ..
            } => Some((handle, bone_id)),
            _ => None,
        };
        self.shared.pending_plays.fetch_add(1, Ordering::AcqRel);
        if self
            .tx
            .try_send(AudioControlMsg::Play { voice_id, req })
            .is_ok()
        {
            if let Some((handle, bone_id)) = entity_attachment {
                if let Ok(mut tracked) = self.tracked_entity_voices.try_lock() {
                    tracked.push((voice_id, handle, bone_id));
                }
            }
            voice_id
        } else {
            self.shared.pending_plays.fetch_sub(1, Ordering::AcqRel);
            0
        }
    }

    /// Append live mono PCM samples to an active streaming voice non-blockingly.
    pub fn push_pcm_stream(&self, voice_id: u64, samples_mono: &[f32]) {
        let _ = self.tx.try_send(AudioControlMsg::PushStream {
            voice_id,
            samples: samples_mono.to_vec(),
        });
    }

    /// Signal end-of-stream for an active streaming voice so it finishes cleanly after draining.
    pub fn finish_pcm_stream(&self, voice_id: u64) {
        let _ = self
            .tx
            .try_send(AudioControlMsg::FinishStream { voice_id });
    }

    /// Stop an active voice immediately (non-blocking).
    pub fn stop(&self, voice_id: u64) {
        if let Ok(mut tracked) = self.tracked_entity_voices.try_lock() {
            tracked.retain(|(id, _, _)| *id != voice_id);
        }
        let _ = self.tx.try_send(AudioControlMsg::Stop { voice_id });
    }

    /// Stop all currently active voices (non-blocking).
    pub fn stop_all(&self) {
        if let Ok(mut tracked) = self.tracked_entity_voices.try_lock() {
            tracked.clear();
        }
        let _ = self.tx.try_send(AudioControlMsg::StopAll);
    }

    /// Set a mix bus volume gain (non-blocking).
    pub fn set_bus_gain(&self, bus: AudioBus, gain: f32) {
        let _ = self
            .tx
            .try_send(AudioControlMsg::SetBusGain { bus, gain });
    }

    /// Update continuous breath/whisper/friction foley modulation parameters (non-blocking).
    pub fn set_foley_params(&self, params: VoiceParamUpdate) {
        let _ = self
            .tx
            .try_send(AudioControlMsg::SetFoleyParams { params });
    }

    /// Attach a looping `.wav`/`.ogg` clip to a continuous foley bed slot (non-blocking).
    pub fn attach_foley_bed(&self, kind: FoleyBedKind, clip: AudioClipBuffer) {
        let bit = foley_bed_bit(kind);
        if clip.sample_rate > 0 && !clip.samples_mono.is_empty() {
            self.shared
                .attached_foley_bed_mask
                .fetch_or(bit, Ordering::AcqRel);
        } else {
            self.shared
                .attached_foley_bed_mask
                .fetch_and(!bit, Ordering::AcqRel);
        }
        let _ = self
            .tx
            .try_send(AudioControlMsg::AttachFoleyBed { kind, clip });
    }

    /// Clear a continuous foley bed (silent unless procedural synthesis fallback is enabled).
    pub fn clear_foley_bed(&self, kind: FoleyBedKind) {
        let bit = foley_bed_bit(kind);
        self.shared
            .attached_foley_bed_mask
            .fetch_and(!bit, Ordering::AcqRel);
        let _ = self.tx.try_send(AudioControlMsg::ClearFoleyBed { kind });
    }

    /// Returns `true` if at least one decoded looping foley bed is attached (lock-free).
    pub fn has_any_foley_bed(&self) -> bool {
        self.shared
            .attached_foley_bed_mask
            .load(Ordering::Acquire)
            != 0
    }

    /// Send a compact [`AudioWorldUpdate`] (listener pose + emitting entities only) non-blockingly.
    pub fn sync_world_update(&self, update: AudioWorldUpdate) {
        let _ = self
            .tx
            .try_send(AudioControlMsg::SyncWorldUpdate { update });
    }

    /// Extract a minimal [`AudioWorldUpdate`] from `world` (containing ONLY listener pose and
    /// currently tracked emitting entity/bone positions — zero [`WorldSnapshot`] cloning) and
    /// dispatch it non-blockingly to the mix thread.
    pub fn sync_world(&self, world: &WorldSnapshot) {
        if !self.has_active_voices() {
            if let Ok(mut tracked) = self.tracked_entity_voices.try_lock() {
                tracked.clear();
            }
            return;
        }
        let update = if let Ok(mut tracked) = self.tracked_entity_voices.try_lock() {
            let targets: Vec<(EntityHandle, Option<u16>)> = tracked
                .iter()
                .map(|&(_, handle, bone_id)| (handle, bone_id))
                .collect();
            let update = AudioWorldUpdate::from_world_snapshot_for_targets(world, &targets);
            tracked.retain(|(_, handle, _)| update.entities.iter().any(|e| e.handle == *handle));
            update
        } else {
            AudioWorldUpdate::from_world_snapshot(world)
        };
        self.sync_world_update(update);
    }

    /// Non-blocking, lock-free O(1) snapshot drain of the latest per-entity lipsync windows
    /// produced by `"backlot-audio-mix"`.
    ///
    /// Returns an empty `Vec` if no new snapshot was published since the last drain or if no
    /// lipsync-enabled entity voices are currently speaking.
    pub fn drain_latest_lipsync_windows(&self) -> Vec<LipsyncWindow> {
        let mut out = Vec::new();
        let _ = self.poll_latest_lipsync_windows(&mut out);
        out
    }

    /// Non-blocking, lock-free O(1) poll into a reusable `out` buffer.
    ///
    /// Returns `true` iff a fresh mix pass was published since the last call (when speech ends,
    /// one final fresh empty snapshot is published so callers can decay lipsync smoothly without
    /// frame-rate jitter between 10 ms audio periods).
    pub fn poll_latest_lipsync_windows(&self, out: &mut Vec<LipsyncWindow>) -> bool {
        match self.lipsync_consumer.try_lock() {
            Ok(mut consumer) => consumer.poll_into(out),
            Err(TryLockError::Poisoned(p)) => p.into_inner().poll_into(out),
            Err(TryLockError::WouldBlock) => false,
        }
    }

    /// Deterministically mix `num_frames` stereo samples on the mixer thread and return PCM + stats.
    /// Intended for offline deterministic testing and headless simulation.
    pub fn render_offline_frames(&self, num_frames: usize) -> (Vec<f32>, AudioMixStats) {
        let (reply, rx) = mpsc::sync_channel(1);
        if self
            .tx
            .send(AudioControlMsg::RenderOffline { num_frames, reply })
            .is_ok()
        {
            rx.recv().unwrap_or_default()
        } else {
            (Vec::new(), AudioMixStats::default())
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        let _ = self.tx.try_send(AudioControlMsg::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}
