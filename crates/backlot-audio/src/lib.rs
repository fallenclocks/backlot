//! Off-thread 3D spatial audio mixer, Virtual Radio station registry, `[[audio_overrides]]`
//! replacer, and audio-driven `FACIAL_*` viseme lip-sync generator.

pub mod lipsync;
pub mod overrides;
pub mod pcm;
pub mod radio;
pub mod spatial;

pub use lipsync::{LipsyncAnalyzer, LipsyncFrame, VisemeKind};
pub use overrides::{AudioOverrideRegistry, AudioOverrideSpec, ResolvedAudioOverride};
pub use pcm::{AudioClipBuffer, AudioError, AudioFormat, OggCodec, OggHeaderInfo, MAX_AUDIO_FILE_BYTES};
pub use radio::{NowPlayingTrack, RadioStationSpec, RadioTrackSpec, VirtualRadioRegistry};
pub use spatial::{
    compute_spatial_pan_and_gain, AudioAttachment, AudioBus, AudioEngine, AudioMixStats,
    AudioMixer, AudioPlayRequest, ListenerPose, SpatialMixParams, DEFAULT_OUTPUT_SAMPLE_RATE,
    MAX_ACTIVE_VOICES,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use backlot_bridge::{resolve_bone_id, ActorSnapshot, SkeletonMetrics, TransformPod, WorldSnapshot};

    use super::*;

    fn sine_wave(freq_hz: f32, sample_rate: u32, num_samples: usize, amp: f32) -> Vec<f32> {
        (0..num_samples)
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                (2.0 * std::f32::consts::PI * freq_hz * t).sin() * amp
            })
            .collect()
    }

    #[test]
    fn wav_ogg_and_raw_pcm_roundtrip() {
        let src = sine_wave(440.0, 48_000, 480, 0.5);
        let wav = AudioClipBuffer::encode_wav_pcm16_mono(&src, 48_000);
        let decoded = AudioClipBuffer::from_wav_bytes(&wav).expect("decode WAV");
        assert_eq!(decoded.sample_rate, 48_000);
        assert_eq!(decoded.samples_mono.len(), 480);
        assert!((decoded.samples_mono[10] - src[10]).abs() < 1e-3);

        // Minimal OggS + \x01vorbis identification packet validates cleanly.
        let mut ogg = Vec::new();
        ogg.extend_from_slice(b"OggS");
        ogg.resize(26, 0);
        ogg.push(1); // 1 segment
        ogg.push(30); // 30-byte segment
        ogg.extend_from_slice(b"\x01vorbis");
        ogg.extend_from_slice(&0u32.to_le_bytes());
        ogg.push(2); // stereo
        ogg.extend_from_slice(&44_100u32.to_le_bytes());
        ogg.resize(28 + 30, 0);
        let info = AudioClipBuffer::parse_ogg_header(&ogg).expect("parse vorbis header");
        assert_eq!(info.codec, OggCodec::Vorbis);
        assert_eq!(info.channels, 2);
        assert_eq!(info.sample_rate, 44_100);
        assert!(matches!(
            AudioClipBuffer::from_ogg_or_pcm_fallback(&ogg),
            Err(AudioError::UnsupportedFormat(_))
        ));

        let pcm_f32 = AudioClipBuffer::from_pcm_f32(&[0.5, -0.5, 0.25, 0.75], 16_000, 2)
            .expect("downmix stereo f32");
        assert_eq!(pcm_f32.samples_mono, vec![0.0, 0.5]);
    }

    #[test]
    fn spatial_equal_power_panning_and_interior_occlusion() {
        let listener = ListenerPose::default();
        let right_side = compute_spatial_pan_and_gain(&listener, [5.0, 0.0, 0.0], 0, 1.5, 40.0, 1.0, 0.35);
        let left_side = compute_spatial_pan_and_gain(&listener, [-5.0, 0.0, 0.0], 0, 1.5, 40.0, 1.0, 0.35);
        assert!(right_side.right_gain > right_side.left_gain * 5.0);
        assert!(left_side.left_gain > left_side.right_gain * 5.0);
        assert!(!right_side.occluded);
        assert!((right_side.lpf_alpha - 1.0).abs() < 1e-6);

        let occluded = compute_spatial_pan_and_gain(&listener, [5.0, 0.0, 0.0], 42, 1.5, 40.0, 1.0, 0.35);
        assert!(occluded.occluded);
        assert!(occluded.right_gain < right_side.right_gain * 0.4);
        assert!(occluded.lpf_alpha < 0.3);
    }

    #[test]
    fn audio_engine_tracks_entity_stops_on_despawn_and_feeds_lipsync() {
        let actor_handle = backlot_bridge::EntityHandle::new(7, 1);
        let player_handle = backlot_bridge::EntityHandle::new(1, 1);
        let mut world = WorldSnapshot {
            player_handle,
            interior_id: 0,
            listener_transform: Some(TransformPod::IDENTITY),
            actors: vec![
                ActorSnapshot {
                    handle: player_handle,
                    actor_seed: 1,
                    archetype_hash: 0x1000,
                    root: TransformPod::IDENTITY,
                    velocity: [0.0; 3],
                    ground_normal: [0.0, 0.0, 1.0],
                    skeleton: SkeletonMetrics::preset_average(),
                    bone_slice: (0, 0),
                    flags: backlot_bridge::ActorStateFlags::IS_PLAYER,
                    wearables: backlot_bridge::WearableFlags::empty(),
                    outfit_hash: 1,
                    health_norm: 1.0,
                    stamina_norm: 1.0,
                    active_anchor_id: None,
                    vehicle_handle: None,
                    vehicle_seat: None,
                    interior_id: 0,
                    active_weapon_hash: 0,
                },
                ActorSnapshot {
                    handle: actor_handle,
                    actor_seed: 7,
                    archetype_hash: 0x1000,
                    root: TransformPod {
                        position: [3.0, 0.0, 0.0],
                        rotation: [0.0, 0.0, 0.0, 1.0],
                    },
                    velocity: [0.0; 3],
                    ground_normal: [0.0, 0.0, 1.0],
                    skeleton: SkeletonMetrics::preset_average(),
                    bone_slice: (0, 0),
                    flags: backlot_bridge::ActorStateFlags::empty(),
                    wearables: backlot_bridge::WearableFlags::empty(),
                    outfit_hash: 7,
                    health_norm: 1.0,
                    stamina_norm: 1.0,
                    active_anchor_id: None,
                    vehicle_handle: None,
                    vehicle_seat: None,
                    interior_id: 0,
                    active_weapon_hash: 0,
                },
            ],
            ..WorldSnapshot::default()
        };

        let engine = AudioEngine::new(48_000);
        let clip = AudioClipBuffer {
            sample_rate: 48_000,
            samples_mono: sine_wave(180.0, 48_000, 4_800, 0.7),
        };
        let voice_id = engine.play(AudioPlayRequest {
            clip,
            bus: AudioBus::Voice,
            attachment: AudioAttachment::Entity {
                handle: actor_handle,
                bone_id: None,
                offset: [0.0; 3],
            },
            enable_lipsync: true,
            ..AudioPlayRequest::default()
        });
        assert_ne!(voice_id, 0);

        engine.sync_world(&world);
        let (buf, stats) = engine.render_offline_frames(960);
        assert_eq!(buf.len(), 960 * 2);
        assert!(stats.peak_abs > 0.05);
        assert_eq!(stats.lipsync_windows.len(), 1);

        let mut lipsync = LipsyncAnalyzer::new();
        let (ent, win, sr) = &stats.lipsync_windows[0];
        let frame = lipsync.analyze_pcm_window(*ent, win, *sr);
        assert!(frame.jaw_open > 0.05);
        let bones = LipsyncAnalyzer::to_bone_pose_overrides(&frame);
        assert_eq!(bones[0].bone_id, resolve_bone_id("FACIAL_jaw"));

        // Despawn actor -> voice stops on next sync_world and lipsync decays cleanly to zero.
        world.actors.retain(|a| a.handle != actor_handle);
        engine.sync_world(&world);
        let (_buf2, stats2) = engine.render_offline_frames(256);
        assert_eq!(stats2.active_voices, 0);

        let empty_speaking = BTreeSet::new();
        for _ in 0..10 {
            let _ = lipsync.decay_silent_entities(&empty_speaking, 0.05);
        }
        assert_eq!(lipsync.active_entity_count(), 0);
    }

    #[test]
    fn virtual_radio_and_audio_overrides_work_deterministically() {
        let mut radio = VirtualRadioRegistry::new();
        radio.register_station(RadioStationSpec {
            id: "leonida_synth".into(),
            display_name: "Vice Synthwave".into(),
            genre: "Synthwave".into(),
            frequency_mhz: 101.5,
            shuffle: false,
            tracks: vec![
                RadioTrackSpec {
                    id: "t1".into(),
                    title: "Neon Causeway".into(),
                    artist: "Sunset".into(),
                    source_path: "audio/neon.wav".into(),
                    duration_sec: 120.0,
                    is_dj_intro: false,
                },
                RadioTrackSpec {
                    id: "t2".into(),
                    title: "Midnight Strip".into(),
                    artist: "Palms".into(),
                    source_path: "audio/midnight.wav".into(),
                    duration_sec: 180.0,
                    is_dj_intro: false,
                },
            ],
        });
        assert!(radio.tune(Some("leonida_synth")));
        let now = radio.now_playing(150.0).expect("mid playlist");
        assert_eq!(now.track_id, "t2");
        assert!((now.offset_sec - 30.0).abs() < 1e-3);

        let spec = AudioOverrideSpec {
            id: "custom_pistol".into(),
            target_sound_set: Some("WEAPONS_PLAYER".into()),
            target_sound_name: "PTL_FIRE".into(),
            replacement_paths: vec!["audio/pistol_crack.wav".into()],
            chance: 1.0,
            volume_scale: 1.15,
            pitch_scale: 0.98,
            bus: AudioBus::Sfx,
            subtitle: Some("[Gunshot]".into()),
            enable_lipsync: false,
        };
        let reg = AudioOverrideRegistry::from_pack_rules([("acme.sfx", std::slice::from_ref(&spec))]);
        let hit = reg
            .resolve("PTL_FIRE", Some("weapons_player"), 42)
            .expect("override matched case-insensitively");
        assert_eq!(hit.replacement_path, "audio/pistol_crack.wav");
        assert_eq!(hit.subtitle.as_deref(), Some("[Gunshot]"));
        assert!(reg.resolve("PTL_FIRE", Some("AMBIENT"), 42).is_none());
    }
}
