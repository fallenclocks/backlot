use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread,
};

use backlot_bridge::{EntityHandle, TransformPod, WorldSnapshot};
use serde::{Deserialize, Serialize};

use crate::pcm::AudioClipBuffer;

/// Maximum simultaneous mixing voices permitted by [`AudioMixer`].
pub const MAX_ACTIVE_VOICES: usize = 64;
/// Default stereo mixing output rate in Hz.
pub const DEFAULT_OUTPUT_SAMPLE_RATE: u32 = 48_000;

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
        let dot_r = dir[0] * listener.right[0] + dir[1] * listener.right[1] + dir[2] * listener.right[2];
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
struct ActiveVoice {
    voice_id: u64,
    clip: AudioClipBuffer,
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
    cursor_frames: f64,
    lpf_state: f32,
}

/// Deterministic software 3D stereo audio mixer with equal-power panning, interior LPF occlusion,
/// live entity/bone tracking, and PCM TTS stream ingestion.
#[derive(Debug, Clone)]
pub struct AudioMixer {
    output_sample_rate: u32,
    next_voice_id: u64,
    listener: ListenerPose,
    bus_gains: BTreeMap<AudioBus, f32>,
    voices: Vec<ActiveVoice>,
}

impl Default for AudioMixer {
    fn default() -> Self {
        Self::new(DEFAULT_OUTPUT_SAMPLE_RATE)
    }
}

impl AudioMixer {
    /// Construct a new [`AudioMixer`] targeting `output_sample_rate` Hz (clamped `>= 8000`).
    pub fn new(output_sample_rate: u32) -> Self {
        let mut bus_gains = BTreeMap::new();
        bus_gains.insert(AudioBus::Master, 1.0);
        bus_gains.insert(AudioBus::Voice, 1.0);
        bus_gains.insert(AudioBus::Sfx, 1.0);
        bus_gains.insert(AudioBus::Radio, 0.85);
        bus_gains.insert(AudioBus::Ambient, 0.75);
        Self {
            output_sample_rate: output_sample_rate.max(8_000),
            next_voice_id: 1,
            listener: ListenerPose::default(),
            bus_gains,
            voices: Vec::new(),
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
        let voice_id = self.next_voice_id;
        self.next_voice_id = self.next_voice_id.saturating_add(1).max(1);
        let initial_pos = match req.attachment {
            AudioAttachment::WorldPosition(p) => p,
            AudioAttachment::Entity { offset, .. } => offset,
            AudioAttachment::NonSpatial => [0.0; 3],
        };
        self.voices.push(ActiveVoice {
            voice_id,
            clip: req.clip,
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
            cursor_frames: 0.0,
            lpf_state: 0.0,
        });
        voice_id
    }

    /// Append live mono PCM samples (for streaming TTS dialogue) to an active `voice_id`.
    pub fn push_pcm_stream(&mut self, voice_id: u64, samples_mono: &[f32]) -> bool {
        let Some(voice) = self.voices.iter_mut().find(|v| v.voice_id == voice_id) else {
            return false;
        };
        voice
            .clip
            .samples_mono
            .extend(samples_mono.iter().copied().filter(|s| s.is_finite()));
        true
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

    /// Synchronize listener pose and all entity/bone-attached voice transforms from [`WorldSnapshot`].
    pub fn sync_world(&mut self, world: &WorldSnapshot) {
        if let Some(t) = world.listener_transform {
            self.listener = ListenerPose::from_transform(t, world.interior_id);
        } else if let Some(player) = world.actors.iter().find(|a| a.handle == world.player_handle) {
            let interior = if player.interior_id != 0 {
                player.interior_id
            } else {
                world.interior_id
            };
            self.listener = ListenerPose::from_transform(player.root, interior);
        } else {
            self.listener.interior_id = world.interior_id;
        }

        let actor_map: BTreeMap<EntityHandle, &backlot_bridge::ActorSnapshot> =
            world.actors.iter().map(|a| (a.handle, a)).collect();
        let mut despawned_indices = Vec::new();
        for (idx, voice) in self.voices.iter_mut().enumerate() {
            if let AudioAttachment::Entity {
                handle,
                bone_id,
                offset,
            } = voice.attachment
            {
                let Some(actor) = actor_map.get(&handle) else {
                    despawned_indices.push(idx);
                    continue;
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
        }
        for idx in despawned_indices.into_iter().rev() {
            self.voices.remove(idx);
        }
    }

    /// Mix `num_frames` interleaved stereo `[L, R, ...]` samples into `out_interleaved`.
    pub fn mix_stereo_frames(
        &mut self,
        num_frames: usize,
        out_interleaved: &mut [f32],
    ) -> AudioMixStats {
        let frames = num_frames.min(out_interleaved.len() / 2);
        for s in &mut out_interleaved[..(frames * 2)] {
            *s = 0.0;
        }
        if frames == 0 {
            return AudioMixStats::default();
        }

        let master = self.bus_gain(AudioBus::Master);
        let listener = self.listener;
        let out_sr = f64::from(self.output_sample_rate);
        let mut stats = AudioMixStats::default();
        let mut finished = BTreeSet::new();

        for voice in &mut self.voices {
            if voice.clip.samples_mono.is_empty() || voice.clip.sample_rate == 0 {
                finished.insert(voice.voice_id);
                continue;
            }
            let bus_gain = self.bus_gains.get(&voice.bus).copied().unwrap_or(1.0);
            let mix = match voice.attachment {
                AudioAttachment::NonSpatial => SpatialMixParams {
                    left_gain: std::f32::consts::FRAC_1_SQRT_2,
                    right_gain: std::f32::consts::FRAC_1_SQRT_2,
                    distance_m: 0.0,
                    occluded: false,
                    lpf_alpha: 1.0,
                },
                AudioAttachment::WorldPosition(_) | AudioAttachment::Entity { .. } => {
                    compute_spatial_pan_and_gain(
                        &listener,
                        voice.resolved_pos,
                        voice.interior_id,
                        voice.min_distance_m,
                        voice.max_distance_m,
                        1.0,
                        0.35,
                    )
                }
            };

            let gain_scale = master * bus_gain * voice.volume;
            let step = (f64::from(voice.clip.sample_rate) * f64::from(voice.pitch)) / out_sr;
            let len = voice.clip.samples_mono.len();
            let mut sum_sq = 0.0f32;
            let mut rendered = 0usize;
            let mut lipsync_buf = if voice.enable_lipsync {
                Some(Vec::with_capacity(frames))
            } else {
                None
            };

            for f in 0..frames {
                let mut pos = voice.cursor_frames;
                if pos >= len as f64 {
                    if voice.looping {
                        pos %= len as f64;
                        voice.cursor_frames = pos;
                    } else {
                        finished.insert(voice.voice_id);
                        break;
                    }
                }
                let i0 = (pos.floor() as usize).min(len - 1);
                let frac = (pos - i0 as f64) as f32;
                let s0 = voice.clip.samples_mono[i0];
                let s1 = if i0 + 1 < len {
                    voice.clip.samples_mono[i0 + 1]
                } else if voice.looping {
                    voice.clip.samples_mono[0]
                } else {
                    s0
                };
                let raw = s0 + (s1 - s0) * frac;
                // 1-pole low-pass occlusion filter for muffled cross-interior emitters.
                voice.lpf_state += mix.lpf_alpha * (raw - voice.lpf_state);
                let sample = voice.lpf_state * gain_scale;

                out_interleaved[f * 2] += sample * mix.left_gain;
                out_interleaved[f * 2 + 1] += sample * mix.right_gain;
                sum_sq += sample * sample;
                rendered += 1;
                if let Some(ref mut lb) = lipsync_buf {
                    lb.push(raw);
                }
                voice.cursor_frames += step;
            }

            if rendered > 0 {
                stats
                    .voice_rms
                    .insert(voice.voice_id, (sum_sq / rendered as f32).sqrt());
            }
            if let Some(lb) = lipsync_buf {
                if !lb.is_empty() {
                    if let AudioAttachment::Entity { handle, .. } = voice.attachment {
                        stats
                            .lipsync_windows
                            .push((handle, lb, self.output_sample_rate));
                    }
                }
            }
        }

        if !finished.is_empty() {
            self.voices.retain(|v| !finished.contains(&v.voice_id));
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
}

enum AudioControlMsg {
    Play {
        req: AudioPlayRequest,
        reply: mpsc::SyncSender<u64>,
    },
    PushStream {
        voice_id: u64,
        samples: Vec<f32>,
    },
    Stop {
        voice_id: u64,
    },
    StopAll,
    SetBusGain {
        bus: AudioBus,
        gain: f32,
    },
    SyncWorld {
        world: WorldSnapshot,
    },
    RenderOffline {
        num_frames: usize,
        reply: mpsc::SyncSender<(Vec<f32>, AudioMixStats)>,
    },
    Shutdown,
}

/// Off-thread 3D spatial audio engine owning an [`AudioMixer`] on `"backlot-audio-mix"`.
pub struct AudioEngine {
    tx: mpsc::Sender<AudioControlMsg>,
    active_voices: Arc<AtomicUsize>,
    worker: Option<thread::JoinHandle<()>>,
}

impl std::fmt::Debug for AudioEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioEngine")
            .field("active_voices", &self.active_voice_count())
            .finish()
    }
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new(DEFAULT_OUTPUT_SAMPLE_RATE)
    }
}

impl AudioEngine {
    /// Launch a background `"backlot-audio-mix"` thread without opening live OS audio devices.
    pub fn new(output_sample_rate: u32) -> Self {
        let (tx, rx) = mpsc::channel::<AudioControlMsg>();
        let active_voices = Arc::new(AtomicUsize::new(0));
        let active_ref = Arc::clone(&active_voices);
        let builder = thread::Builder::new().name("backlot-audio-mix".into());
        let handle = builder
            .spawn(move || {
                let mut mixer = AudioMixer::new(output_sample_rate);
                while let Ok(msg) = rx.recv() {
                    match msg {
                        AudioControlMsg::Play { req, reply } => {
                            let id = mixer.play(req);
                            active_ref.store(mixer.active_voice_count(), Ordering::Release);
                            let _ = reply.send(id);
                        }
                        AudioControlMsg::PushStream { voice_id, samples } => {
                            let _ = mixer.push_pcm_stream(voice_id, &samples);
                        }
                        AudioControlMsg::Stop { voice_id } => {
                            let _ = mixer.stop(voice_id);
                            active_ref.store(mixer.active_voice_count(), Ordering::Release);
                        }
                        AudioControlMsg::StopAll => {
                            mixer.stop_all();
                            active_ref.store(0, Ordering::Release);
                        }
                        AudioControlMsg::SetBusGain { bus, gain } => {
                            mixer.set_bus_gain(bus, gain);
                        }
                        AudioControlMsg::SyncWorld { world } => {
                            mixer.sync_world(&world);
                            active_ref.store(mixer.active_voice_count(), Ordering::Release);
                        }
                        AudioControlMsg::RenderOffline { num_frames, reply } => {
                            let mut buf = vec![0.0f32; num_frames.saturating_mul(2)];
                            let stats = mixer.mix_stereo_frames(num_frames, &mut buf);
                            active_ref.store(mixer.active_voice_count(), Ordering::Release);
                            let _ = reply.send((buf, stats));
                        }
                        AudioControlMsg::Shutdown => break,
                    }
                }
            })
            .ok();

        Self {
            tx,
            active_voices,
            worker: handle,
        }
    }

    pub fn active_voice_count(&self) -> usize {
        self.active_voices.load(Ordering::Acquire)
    }

    pub fn has_active_voices(&self) -> bool {
        self.active_voice_count() > 0
    }

    pub fn play(&self, req: AudioPlayRequest) -> u64 {
        let (reply, rx) = mpsc::sync_channel(1);
        if self.tx.send(AudioControlMsg::Play { req, reply }).is_ok() {
            rx.recv().unwrap_or(0)
        } else {
            0
        }
    }

    pub fn push_pcm_stream(&self, voice_id: u64, samples_mono: &[f32]) {
        let _ = self.tx.send(AudioControlMsg::PushStream {
            voice_id,
            samples: samples_mono.to_vec(),
        });
    }

    pub fn stop(&self, voice_id: u64) {
        let _ = self.tx.send(AudioControlMsg::Stop { voice_id });
    }

    pub fn stop_all(&self) {
        let _ = self.tx.send(AudioControlMsg::StopAll);
    }

    pub fn set_bus_gain(&self, bus: AudioBus, gain: f32) {
        let _ = self.tx.send(AudioControlMsg::SetBusGain { bus, gain });
    }

    pub fn sync_world(&self, world: &WorldSnapshot) {
        if self.has_active_voices() {
            let _ = self.tx.send(AudioControlMsg::SyncWorld {
                world: world.clone(),
            });
        }
    }

    /// Deterministically mix `num_frames` stereo samples on the mixer thread and return PCM + stats.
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
        let _ = self.tx.send(AudioControlMsg::Shutdown);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}
