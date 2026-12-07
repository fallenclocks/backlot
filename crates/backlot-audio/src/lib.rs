//! Off-thread 3D spatial audio mixer, live Windows WASAPI shared-mode output backend,
//! continuous click-free foley bus, pure-Rust Ogg Vorbis/WAV/PCM decoder, Virtual Radio
//! station registry, `[[audio_overrides]]` replacer, and audio-driven `FACIAL_*` viseme lip-sync.

pub mod foley;
pub mod lipsync;
pub mod output;
pub mod overrides;
pub mod pcm;
pub mod radio;
pub mod spatial;

pub use foley::{
    ContinuousFoleyBus, FoleyBedKind, VoiceParamUpdate, DEFAULT_FOLEY_SMOOTH_TAU_SEC,
};
pub use lipsync::{
    LipsyncAnalyzer, LipsyncFrame, VisemeKind, DEFAULT_LIPSYNC_DECAY_TAU_SEC,
    DEFAULT_LIPSYNC_SMOOTH_TAU_SEC,
};
pub use output::{
    f32_to_i16_sample, open_live_or_null_sink, AudioOutputConfig, AudioOutputError,
    AudioOutputSink, NullAudioSink, OutputBackendKind, OutputSampleFormat,
};
#[cfg(target_os = "windows")]
pub use output::WasapiOutputSink;
pub use overrides::{AudioOverrideRegistry, AudioOverrideSpec, ResolvedAudioOverride};
pub use pcm::{
    AudioClipBuffer, AudioError, AudioFormat, OggCodec, OggHeaderInfo, MAX_AUDIO_FILE_BYTES,
    MAX_DECODED_AUDIO_SAMPLES,
};
pub use radio::{
    NowPlayingTrack, RadioStationSpec, RadioTrackSpec, VirtualRadioRegistry,
    DEFAULT_RADIO_SHUFFLE_SEED,
};
pub use spatial::{
    compute_spatial_pan_and_gain, AudioAttachment, AudioBus, AudioEngine, AudioEntityPose,
    AudioMixStats, AudioMixer, AudioPlayRequest, AudioWorldUpdate, LipsyncWindow, ListenerPose,
    SpatialMixParams, DEFAULT_OUTPUT_SAMPLE_RATE, MAX_ACTIVE_VOICES, STREAM_IDLE_TIMEOUT_SEC,
    STREAM_MAX_BUFFER_SEC,
};

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::{Duration, Instant},
    };

    use backlot_bridge::{
        resolve_bone_id, ActorSnapshot, EntityHandle, SkeletonMetrics, TransformPod, WorldSnapshot,
    };

    use super::*;

    fn sine_wave(freq_hz: f32, sample_rate: u32, num_samples: usize, amp: f32) -> Vec<f32> {
        (0..num_samples)
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                (2.0 * std::f32::consts::PI * freq_hz * t).sin() * amp
            })
            .collect()
    }

    fn make_actor(handle: EntityHandle, pos: [f32; 3], interior_id: u32, is_player: bool) -> ActorSnapshot {
        ActorSnapshot {
            handle,
            actor_seed: u64::from(handle.raw),
            archetype_hash: 0x1000,
            root: TransformPod {
                position: pos,
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags: if is_player {
                backlot_bridge::ActorStateFlags::IS_PLAYER
            } else {
                backlot_bridge::ActorStateFlags::empty()
            },
            wearables: backlot_bridge::WearableFlags::empty(),
            outfit_hash: u64::from(handle.raw),
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id,
            active_weapon_hash: 0,
            anatomy_key: backlot_bridge::AnatomyIdentityKey::default(),
        }
    }

    /// Minimal LSB-first Vorbis bit writer for constructing spec-compliant Ogg Vorbis test fixtures.
    struct BitWriter {
        bytes: Vec<u8>,
        cur_byte: u8,
        bit_pos: u8,
    }

    impl BitWriter {
        fn new() -> Self {
            Self {
                bytes: Vec::new(),
                cur_byte: 0,
                bit_pos: 0,
            }
        }

        fn write_bits(&mut self, value: u32, bits: u8) {
            for i in 0..bits {
                if ((value >> i) & 1) != 0 {
                    self.cur_byte |= 1 << self.bit_pos;
                }
                self.bit_pos += 1;
                if self.bit_pos == 8 {
                    self.bytes.push(self.cur_byte);
                    self.cur_byte = 0;
                    self.bit_pos = 0;
                }
            }
        }

        fn write_bytes(&mut self, data: &[u8]) {
            for &b in data {
                self.write_bits(u32::from(b), 8);
            }
        }

        fn finish(mut self) -> Vec<u8> {
            if self.bit_pos > 0 {
                self.bytes.push(self.cur_byte);
            }
            self.bytes
        }
    }

    fn ogg_crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0;
        for &byte in data {
            crc ^= u32::from(byte) << 24;
            for _ in 0..8 {
                if (crc & 0x8000_0000) != 0 {
                    crc = (crc << 1) ^ 0x04C1_1DB7;
                } else {
                    crc <<= 1;
                }
            }
        }
        crc
    }

    fn wrap_ogg_page(
        packets: &[&[u8]],
        header_type: u8,
        granule_pos: u64,
        serial: u32,
        seq_no: u32,
    ) -> Vec<u8> {
        let mut lacing = Vec::new();
        let mut payload = Vec::new();
        for pkt in packets {
            let mut rem = pkt.len();
            while rem >= 255 {
                lacing.push(255u8);
                rem -= 255;
            }
            lacing.push(rem as u8);
            payload.extend_from_slice(pkt);
        }
        let mut page = Vec::with_capacity(27 + lacing.len() + payload.len());
        page.extend_from_slice(b"OggS");
        page.push(0); // stream_structure_version
        page.push(header_type);
        page.extend_from_slice(&granule_pos.to_le_bytes());
        page.extend_from_slice(&serial.to_le_bytes());
        page.extend_from_slice(&seq_no.to_le_bytes());
        page.extend_from_slice(&0u32.to_le_bytes()); // CRC placeholder
        page.push(lacing.len() as u8);
        page.extend_from_slice(&lacing);
        page.extend_from_slice(&payload);
        let crc = ogg_crc32(&page);
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        page
    }

    /// Synthesize a small 100% spec-compliant mono 48 kHz Ogg Vorbis bitstream with non-zero audio
    /// packets to exercise real `lewton` Ogg Vorbis decoding end-to-end without external fixtures.
    fn synthesize_valid_ogg_vorbis_fixture() -> Vec<u8> {
        // 1. Identification header (mono, 48_000 Hz, blocksize_0 = 64, blocksize_1 = 64).
        let mut ident = Vec::new();
        ident.extend_from_slice(b"\x01vorbis");
        ident.extend_from_slice(&0u32.to_le_bytes()); // vorbis_version
        ident.push(1); // audio_channels = 1
        ident.extend_from_slice(&48_000u32.to_le_bytes()); // audio_sample_rate
        ident.extend_from_slice(&0i32.to_le_bytes()); // bitrate_maximum
        ident.extend_from_slice(&0i32.to_le_bytes()); // bitrate_nominal
        ident.extend_from_slice(&0i32.to_le_bytes()); // bitrate_minimum
        ident.push(0x66); // blocksize_0 = 2^6 = 64, blocksize_1 = 2^6 = 64
        ident.push(1); // framing_flag

        // 2. Comment header.
        let mut comment = Vec::new();
        comment.extend_from_slice(b"\x03vorbis");
        comment.extend_from_slice(&0u32.to_le_bytes()); // vendor length = 0
        comment.extend_from_slice(&0u32.to_le_bytes()); // user comment count = 0
        comment.push(1); // framing_flag

        // 3. Setup header (1 codebook with 2 entries, 1 floor1, 1 residue0, 1 mapping, 1 mode).
        let mut setup = BitWriter::new();
        setup.write_bytes(b"\x05vorbis");
        setup.write_bits(0, 8); // codebook_count - 1 = 0 (1 codebook)
        // Codebook 0:
        setup.write_bits(0x564342, 24); // sync
        setup.write_bits(1, 16); // dimensions = 1
        setup.write_bits(2, 24); // entries = 2
        setup.write_bits(1, 1); // ordered = true
        setup.write_bits(0, 5); // current_length - 1 = 0 -> length 1
        // ilog(entries - current_entry) = ilog(2) = 2 bits -> number = 2 entries of length 1
        setup.write_bits(2, 2);
        setup.write_bits(1, 4); // lookup_type = 1 (implicitly populated VQ)
        // Vorbis float32(0.0) = 0; Vorbis float32(1.0) = (788 << 21) | 1 = 0x6280_0001
        setup.write_bits(0x0000_0000, 32); // minimum_value = 0.0
        setup.write_bits(0x6280_0001, 32); // delta_value = 1.0
        setup.write_bits(0, 4); // value_bits - 1 = 0 (1 bit per multiplicand)
        setup.write_bits(0, 1); // sequence_p = false
        // lookup1_values(entries=2, dims=1) = 2 multiplicands (1 bit each): [0, 1] -> [0.0, 1.0]
        setup.write_bits(0, 1);
        setup.write_bits(1, 1);

        // Time domain transforms (1 dummy zero)
        setup.write_bits(0, 6);
        setup.write_bits(0, 16);

        // Floors (1 Floor1)
        setup.write_bits(0, 6); // floor_count - 1 = 0
        setup.write_bits(1, 16); // floor_type = 1
        setup.write_bits(1, 5); // floor1_partitions = 1
        setup.write_bits(0, 4); // partition_class_list[0] = 0
        // class 0:
        setup.write_bits(0, 3); // class_dimensions - 1 = 0 (dim = 1)
        setup.write_bits(0, 2); // class_subclasses = 0 (no masterbook)
        setup.write_bits(1, 8); // subclass_books[0] = book_id + 1 -> codebook 0
        setup.write_bits(0, 2); // floor1_multiplier - 1 = 0 (multiplier = 1 -> range 256 -> 8 bits)
        setup.write_bits(5, 4); // rangebits = 5 (X[1] = 1 << 5 = 32 = blocksize / 2)
        setup.write_bits(16, 5); // X_list[2] = 16

        // Residues (1 Residue0)
        setup.write_bits(0, 6); // residue_count - 1 = 0
        setup.write_bits(0, 16); // residue_type = 0
        setup.write_bits(0, 24); // begin = 0
        setup.write_bits(8, 24); // end = 8
        setup.write_bits(0, 24); // partition_size - 1 = 0 (size = 1)
        setup.write_bits(0, 6); // classifications - 1 = 0 (1 class)
        setup.write_bits(0, 8); // classbook = 0
        // cascade[0]: low_bits = 1 (pass 0 active), bitflag = 0
        setup.write_bits(1, 3);
        setup.write_bits(0, 1);
        setup.write_bits(0, 8); // residue_books[0][0] = codebook 0

        // Mappings (1 Mapping0)
        setup.write_bits(0, 6);
        setup.write_bits(0, 16);
        setup.write_bits(0, 1); // submaps flag = 0 (1 submap)
        setup.write_bits(0, 1); // coupling flag = 0
        setup.write_bits(0, 2); // reserved = 0
        setup.write_bits(0, 8); // submap time configuration placeholder (discarded per spec)
        setup.write_bits(0, 8); // floor = 0
        setup.write_bits(0, 8); // residue = 0

        // Modes (1 Mode)
        setup.write_bits(0, 6);
        setup.write_bits(0, 1); // blockflag = 0 (short 64-sample block)
        setup.write_bits(0, 16); // windowtype = 0
        setup.write_bits(0, 16); // transformtype = 0
        setup.write_bits(0, 8); // mapping = 0
        setup.write_bits(1, 1); // framing = 1
        let setup_pkt = setup.finish();

        // 4. Audio packet (non-zero floor + non-zero residue -> real MDCT audio waveform).
        let mut audio_bw = BitWriter::new();
        audio_bw.write_bits(0, 1); // packet_type = 0 (audio)
        // mode_number uses ilog(1 - 1) = 0 bits
        // Floor1 decode:
        audio_bw.write_bits(1, 1); // nonzero = true
        audio_bw.write_bits(220, 8); // Y[0] = 220 (strong floor amplitude)
        audio_bw.write_bits(220, 8); // Y[1] = 220
        audio_bw.write_bits(0, 1); // Y[2] delta = entry 0 via codebook 0
        // Residue0 decode (8 partitions of size 1, classwords_per_codeword = 1):
        // Each partition interleaves 1 classbook bit (0 -> class 0) + 1 VQ bit (1 -> value 1.0).
        for i in 0..8 {
            audio_bw.write_bits(0, 1); // class 0
            audio_bw.write_bits(if i == 2 { 1 } else { 0 }, 1); // VQ bin 2 = 1.0
        }
        let audio_pkt = audio_bw.finish();

        let serial = 0x1234_5678;
        let mut ogg = Vec::new();
        ogg.extend_from_slice(&wrap_ogg_page(&[&ident], 0x02, 0, serial, 0)); // BOS
        ogg.extend_from_slice(&wrap_ogg_page(&[&comment, &setup_pkt], 0x00, 0, serial, 1));
        // 4 short blocks (blocksize 64 -> overlap-add step = 32 samples per packet after priming)
        ogg.extend_from_slice(&wrap_ogg_page(
            &[&audio_pkt, &audio_pkt, &audio_pkt, &audio_pkt],
            0x04, // EOS
            96,
            serial,
            2,
        ));
        ogg
    }

    #[test]
    fn wav_ogg_and_raw_pcm_roundtrip() {
        let src = sine_wave(440.0, 48_000, 480, 0.5);
        let wav = AudioClipBuffer::encode_wav_pcm16_mono(&src, 48_000);
        let decoded = AudioClipBuffer::from_wav_bytes(&wav).expect("decode WAV");
        assert_eq!(decoded.sample_rate, 48_000);
        assert_eq!(decoded.samples_mono.len(), 480);
        assert!((decoded.samples_mono[10] - src[10]).abs() < 1e-3);

        // Truncated/header-only OggS + \x01vorbis validates header metadata, and real decoder rejects truncated body cleanly.
        let mut truncated_vorbis = Vec::new();
        truncated_vorbis.extend_from_slice(b"OggS");
        truncated_vorbis.resize(26, 0);
        truncated_vorbis.push(1);
        truncated_vorbis.push(30);
        truncated_vorbis.extend_from_slice(b"\x01vorbis");
        truncated_vorbis.extend_from_slice(&0u32.to_le_bytes());
        truncated_vorbis.push(2);
        truncated_vorbis.extend_from_slice(&44_100u32.to_le_bytes());
        truncated_vorbis.resize(28 + 30, 0);
        let info = AudioClipBuffer::parse_ogg_header(&truncated_vorbis).expect("parse vorbis header");
        assert_eq!(info.codec, OggCodec::Vorbis);
        assert_eq!(info.channels, 2);
        assert_eq!(info.sample_rate, 44_100);
        assert!(matches!(
            AudioClipBuffer::from_ogg_or_pcm_fallback(&truncated_vorbis),
            Err(AudioError::InvalidOgg(_))
        ));

        // Opus header parses cleanly and reports UnsupportedFormat.
        let mut opus_stub = Vec::new();
        opus_stub.extend_from_slice(b"OggS");
        opus_stub.resize(26, 0);
        opus_stub.push(1);
        opus_stub.push(19);
        opus_stub.extend_from_slice(b"OpusHead");
        opus_stub.push(1); // version
        opus_stub.push(2); // channels
        opus_stub.extend_from_slice(&0u16.to_le_bytes());
        opus_stub.extend_from_slice(&48_000u32.to_le_bytes());
        opus_stub.resize(28 + 19, 0);
        assert!(matches!(
            AudioClipBuffer::from_ogg_or_pcm_fallback(&opus_stub),
            Err(AudioError::UnsupportedFormat(_))
        ));

        // BLPCM1 PCM-in-Ogg fallback still decodes cleanly.
        let mut blpcm = Vec::new();
        blpcm.extend_from_slice(b"OggS");
        blpcm.resize(26, 0);
        blpcm.push(1);
        blpcm.push(20);
        blpcm.extend_from_slice(b"BLPCM1");
        blpcm.push(1); // mono
        blpcm.push(0); // reserved
        blpcm.extend_from_slice(&24_000u32.to_le_bytes());
        for s in [16384i16, -16384i16, 8192i16, 0i16] {
            blpcm.extend_from_slice(&s.to_le_bytes());
        }
        let blpcm_decoded =
            AudioClipBuffer::from_ogg_or_pcm_fallback(&blpcm).expect("decode BLPCM1 fallback");
        assert_eq!(blpcm_decoded.sample_rate, 24_000);
        assert_eq!(blpcm_decoded.samples_mono.len(), 4);
        assert!((blpcm_decoded.samples_mono[0] - 0.5).abs() < 1e-3);

        let pcm_f32 = AudioClipBuffer::from_pcm_f32(&[0.5, -0.5, 0.25, 0.75], 16_000, 2)
            .expect("downmix stereo f32");
        assert_eq!(pcm_f32.samples_mono, vec![0.0, 0.5]);
    }

    #[test]
    fn ogg_vorbis_real_lewton_decoding_produces_pcm() {
        let ogg_bytes = synthesize_valid_ogg_vorbis_fixture();
        let info = AudioClipBuffer::parse_ogg_header(&ogg_bytes).expect("valid vorbis OggS header");
        assert_eq!(info.codec, OggCodec::Vorbis);
        assert_eq!(info.channels, 1);
        assert_eq!(info.sample_rate, 48_000);

        let decoded = AudioClipBuffer::from_ogg_or_pcm_fallback(&ogg_bytes)
            .expect("decode real Ogg Vorbis stream via lewton");
        assert_eq!(decoded.sample_rate, 48_000);
        assert!(
            decoded.samples_mono.len() >= 64,
            "expected decoded PCM samples, got {}",
            decoded.samples_mono.len()
        );
        assert!(decoded.samples_mono.iter().all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
        let peak = decoded
            .samples_mono
            .iter()
            .fold(0.0f32, |acc, s| acc.max(s.abs()));
        assert!(
            peak > 0.01,
            "expected non-silent decoded Ogg Vorbis waveform, peak={peak}"
        );
    }

    #[test]
    fn spatial_equal_power_panning_and_interior_occlusion() {
        let listener = ListenerPose::default();
        let right_side =
            compute_spatial_pan_and_gain(&listener, [5.0, 0.0, 0.0], 0, 1.5, 40.0, 1.0, 0.35);
        let left_side =
            compute_spatial_pan_and_gain(&listener, [-5.0, 0.0, 0.0], 0, 1.5, 40.0, 1.0, 0.35);
        assert!(right_side.right_gain > right_side.left_gain * 5.0);
        assert!(left_side.left_gain > left_side.right_gain * 5.0);
        assert!(!right_side.occluded);
        assert!((right_side.lpf_alpha - 1.0).abs() < 1e-6);

        let occluded =
            compute_spatial_pan_and_gain(&listener, [5.0, 0.0, 0.0], 42, 1.5, 40.0, 1.0, 0.35);
        assert!(occluded.occluded);
        assert!(occluded.right_gain < right_side.right_gain * 0.4);
        assert!(occluded.lpf_alpha < 0.3);
    }

    #[test]
    fn audio_engine_tracks_entity_stops_on_despawn_and_feeds_lipsync() {
        let actor_handle = EntityHandle::new(7, 1);
        let player_handle = EntityHandle::new(1, 1);
        let mut world = WorldSnapshot {
            player_handle,
            interior_id: 0,
            listener_transform: Some(TransformPod::IDENTITY),
            actors: vec![
                make_actor(player_handle, [0.0; 3], 0, true),
                make_actor(actor_handle, [3.0, 0.0, 0.0], 0, false),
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

        // Lock-free triple-buffered drain also receives the published window without blocking.
        let drained = engine.drain_latest_lipsync_windows();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].entity, actor_handle);
        assert!(drained[0].rms > 0.05);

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
    fn live_audio_engine_nonblocking_world_update_and_lipsync_drain() {
        let actor_handle = EntityHandle::new(12, 1);
        let engine = AudioEngine::with_sink(Box::new(NullAudioSink::new_unpaced(48_000, 480)));
        assert!(engine.is_live_output());
        assert_eq!(engine.output_backend(), OutputBackendKind::Null);

        let voice_id = engine.play(AudioPlayRequest {
            clip: AudioClipBuffer {
                sample_rate: 48_000,
                samples_mono: sine_wave(240.0, 48_000, 48_000, 0.65),
            },
            bus: AudioBus::Voice,
            attachment: AudioAttachment::Entity {
                handle: actor_handle,
                bone_id: None,
                offset: [0.0; 3],
            },
            looping: true,
            enable_lipsync: true,
            ..AudioPlayRequest::default()
        });
        assert_ne!(voice_id, 0);

        engine.sync_world_update(AudioWorldUpdate {
            listener: ListenerPose::default(),
            entities: vec![AudioEntityPose {
                handle: actor_handle,
                position: [2.0, 1.0, 0.0],
                interior_id: 0,
            }],
            bones: Vec::new(),
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut received = Vec::new();
        while Instant::now() < deadline {
            if engine.poll_latest_lipsync_windows(&mut received) && !received.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!received.is_empty(), "live mix thread must publish lipsync windows");
        assert_eq!(received[0].entity, actor_handle);
        assert!(received[0].rms > 0.05);
        assert!(engine.mixed_frames_total() >= 480);

        // Removing the entity via compact AudioWorldUpdate stops the attached voice cleanly.
        engine.sync_world_update(AudioWorldUpdate {
            listener: ListenerPose::default(),
            entities: Vec::new(),
            bones: Vec::new(),
        });
        let stop_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < stop_deadline && engine.active_voice_count() > 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(engine.active_voice_count(), 0);
    }

    #[derive(Debug)]
    struct FaultyDeviceLossSink {
        config: AudioOutputConfig,
        writes_before_loss: Arc<AtomicUsize>,
    }

    impl AudioOutputSink for FaultyDeviceLossSink {
        fn backend_name(&self) -> &'static str {
            "mock-wasapi-faulty"
        }

        fn backend_kind(&self) -> OutputBackendKind {
            OutputBackendKind::WasapiShared
        }

        fn config(&self) -> AudioOutputConfig {
            self.config
        }

        fn wait_for_period(&mut self, _timeout_ms: u32) {
            std::thread::yield_now();
        }

        fn available_frames(&mut self) -> Result<usize, AudioOutputError> {
            Ok(480)
        }

        fn write_stereo_f32(&mut self, interleaved_stereo: &[f32]) -> Result<usize, AudioOutputError> {
            let rem = self.writes_before_loss.load(Ordering::Acquire);
            if rem == 0 {
                return Err(AudioOutputError::DeviceLost {
                    hresult: 0x8889_0004,
                });
            }
            self.writes_before_loss.fetch_sub(1, Ordering::AcqRel);
            Ok(interleaved_stereo.len() / 2)
        }
    }

    #[test]
    fn wasapi_and_null_sink_init_teardown_and_device_loss_fallback() {
        // Test sample conversion edge cases (NaN, Inf, saturation).
        assert_eq!(f32_to_i16_sample(f32::NAN), 0);
        assert_eq!(f32_to_i16_sample(f32::INFINITY), 0);
        assert_eq!(f32_to_i16_sample(1.5), 32767);
        assert_eq!(f32_to_i16_sample(-1.5), -32767);
        assert_eq!(f32_to_i16_sample(0.0), 0);

        // open_live_or_null_sink + AudioEngine::new_live must NEVER fail even on headless CI VMs.
        {
            let mut sink = open_live_or_null_sink(48_000);
            assert!(sink.config().sample_rate >= 8_000);
            assert_eq!(sink.config().channels, 2);
            let silence = vec![0.0f32; 256 * 2];
            let _ = sink.write_stereo_f32(&silence);
        }
        {
            let live_engine = AudioEngine::new_live(48_000);
            assert!(live_engine.is_live_output());
            assert!(matches!(
                live_engine.output_backend(),
                OutputBackendKind::WasapiShared | OutputBackendKind::Null
            ));
            std::thread::sleep(Duration::from_millis(25));
            // Clean teardown on Drop.
        }

        // Mid-stream DeviceLost must fall back seamlessly to NullAudioSink without crashing.
        let faulty = FaultyDeviceLossSink {
            config: AudioOutputConfig {
                sample_rate: 48_000,
                channels: 2,
                buffer_frames: 1440,
                format: OutputSampleFormat::Float32,
            },
            writes_before_loss: Arc::new(AtomicUsize::new(2)),
        };
        let engine = AudioEngine::with_sink(Box::new(faulty));
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && engine.device_fallback_count() == 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(engine.device_fallback_count() >= 1);
        assert_eq!(engine.output_backend(), OutputBackendKind::Null);
        assert!(engine.mixed_frames_total() >= 960);
    }

    #[test]
    fn streaming_tts_bounded_memory_underrun_survival_and_finish() {
        let sr = 16_000u32;
        let mut mixer = AudioMixer::new(sr);
        let voice_id = mixer.play(AudioPlayRequest {
            clip: AudioClipBuffer {
                sample_rate: sr,
                samples_mono: Vec::new(),
            },
            bus: AudioBus::Voice,
            attachment: AudioAttachment::NonSpatial,
            streaming: true,
            ..AudioPlayRequest::default()
        });
        assert_eq!(mixer.active_voice_count(), 1);

        // 1. Bounded ring cap: pushing 15s into a 10s-capped stream keeps buffered length <= 10s.
        let fifteen_sec = vec![0.25f32; sr as usize * 15];
        assert!(mixer.push_pcm_stream(voice_id, &fifteen_sec));
        let max_cap = sr as usize * STREAM_MAX_BUFFER_SEC;
        assert_eq!(mixer.streaming_buffered_samples(voice_id), Some(max_cap));

        // 2. Drain everything + survive a brief 0.5s underrun gap without killing the voice.
        let mut out = vec![0.0f32; 4000 * 2];
        for _ in 0..40 {
            let _ = mixer.mix_stereo_frames(4000, &mut out);
        }
        assert_eq!(mixer.streaming_buffered_samples(voice_id), Some(0));
        assert_eq!(
            mixer.active_voice_count(),
            1,
            "streaming voice must survive draining to empty before finish_pcm_stream"
        );

        // Mix 0.5s of silence during chunk underrun -> voice stays alive and emits near-silence.
        let stats_gap = mixer.mix_stereo_frames(4000, &mut out);
        let stats_gap2 = mixer.mix_stereo_frames(4000, &mut out);
        assert_eq!(mixer.active_voice_count(), 1);
        assert!(stats_gap2.peak_abs < 1e-4, "underrun should output silence");
        let _ = stats_gap;

        // Push a fresh TTS chunk after the underrun -> resumes audio cleanly!
        let next_chunk = sine_wave(300.0, sr, 2000, 0.6);
        assert!(mixer.push_pcm_stream(voice_id, &next_chunk));
        let stats_resumed = mixer.mix_stereo_frames(1000, &mut out);
        assert!(stats_resumed.peak_abs > 0.15);
        assert_eq!(mixer.streaming_buffered_samples(voice_id), Some(1000));

        // 3. Explicit finish_pcm_stream: plays remaining 1000 samples, then terminates cleanly.
        assert!(mixer.finish_pcm_stream(voice_id));
        assert!(!mixer.push_pcm_stream(voice_id, &[0.1, 0.2]));
        let stats_tail = mixer.mix_stereo_frames(1000, &mut out);
        assert!(stats_tail.peak_abs > 0.15);
        assert_eq!(
            mixer.active_voice_count(),
            0,
            "finished streaming voice must terminate once queued samples drain"
        );

        // 4. Stalled unclosed stream auto-reaps after idle timeout.
        let stalled_id = mixer.play(AudioPlayRequest {
            clip: AudioClipBuffer {
                sample_rate: sr,
                samples_mono: Vec::new(),
            },
            streaming: true,
            ..AudioPlayRequest::default()
        });
        assert!(mixer.set_stream_idle_timeout(stalled_id, 0.25));
        let _ = mixer.mix_stereo_frames(2000, &mut out); // 0.125 s
        assert_eq!(mixer.active_voice_count(), 1);
        let _ = mixer.mix_stereo_frames(2500, &mut out); // +0.156 s > 0.25 s
        assert_eq!(
            mixer.active_voice_count(),
            0,
            "stalled unclosed streaming voice must auto-reap on idle timeout"
        );
    }

    #[test]
    fn lipsync_canonical_signs_and_dt_invariance_across_30_60_120_hz() {
        // 1. Verify canonical z_up_rh (-Y forward, +X char-left / -X char-right, +Z up) signs
        //    AND exact RAGE object-space retargeting under R_z(pi) (`cr_skeleton.rs:316,327`).
        let wide_open = LipsyncFrame {
            dominant: VisemeKind::JawOpen,
            jaw_open: 0.8,
            lip_round: 0.0,
            lip_wide: 0.9,
            rms: 0.6,
        };
        let wide_bones = LipsyncAnalyzer::to_bone_pose_overrides(&wide_open);
        let find_bone = |bones: &[backlot_bridge::BonePoseOverride], name: &str| {
            let id = resolve_bone_id(name);
            bones
                .iter()
                .find(|b| b.bone_id == id)
                .copied()
                .expect("expected facial bone override")
        };

        let jaw = find_bone(&wide_bones, "FACIAL_jaw");
        let jaw_t = jaw.local_translation.unwrap();
        let jaw_q = jaw.local_rotation.unwrap();
        // Canonical jaw drops downward (-Z) and rotates chin (0, -1, 0) downward (+X rotation).
        assert!(jaw_t[2] < -0.01);
        assert!(jaw_q[0] > 0.0 && jaw_q[3] > 0.0);
        // Simulate R_z(pi) conjugation (`canonical_quat_to_rage_obj_delta`: [-qx, -qy, qz, qw])
        // applied to RAGE forward chin vector (0, +1, 0): z' = 2 * (-qx) * qw < 0 (downward!).
        let rage_qx = -jaw_q[0];
        let rage_qw = jaw_q[3];
        let rage_chin_z = 2.0 * rage_qx * rage_qw;
        assert!(
            rage_chin_z < -0.1,
            "retargeted RAGE jaw rotation must drop chin downward (-Z), got {rage_chin_z}"
        );

        let l_corner = find_bone(&wide_bones, "FACIAL_L_lipCorner")
            .local_translation
            .unwrap();
        let r_corner = find_bone(&wide_bones, "FACIAL_R_lipCorner")
            .local_translation
            .unwrap();
        // In canonical z_up_rh: char-left is +X, char-right is -X.
        // After R_z(pi) (-x, -y, z) into RAGE: char-left is -X (outward!), char-right is +X (outward!).
        assert!(l_corner[0] > 0.005, "L lip corner must widen outward (+X canonical -> -X RAGE)");
        assert!(r_corner[0] < -0.005, "R lip corner must widen outward (-X canonical -> +X RAGE)");

        // Rounded vowel ("oo"): lips protrude forward (-Y canonical -> +Y RAGE) and corners pull inward.
        let rounded = LipsyncFrame {
            dominant: VisemeKind::LipRound,
            jaw_open: 0.4,
            lip_round: 0.85,
            lip_wide: 0.0,
            rms: 0.5,
        };
        let round_bones = LipsyncAnalyzer::to_bone_pose_overrides(&rounded);
        let l_round = find_bone(&round_bones, "FACIAL_L_lipCorner")
            .local_translation
            .unwrap();
        let r_round = find_bone(&round_bones, "FACIAL_R_lipCorner")
            .local_translation
            .unwrap();
        let upper = find_bone(&round_bones, "FACIAL_upperLipCenter")
            .local_translation
            .unwrap();
        let lower = find_bone(&round_bones, "FACIAL_lowerLipCenter")
            .local_translation
            .unwrap();
        assert!(l_round[1] < -0.004, "L lip corner must protrude forward (-Y canonical)");
        assert!(r_round[1] < -0.004, "R lip corner must protrude forward (-Y canonical)");
        assert!(upper[1] < -0.003, "upper lip must protrude forward (-Y canonical)");
        assert!(lower[1] < -0.003, "lower lip must protrude forward (-Y canonical)");
        assert!(upper[2] > 0.0, "upper lip lifts (+Z)");
        assert!(lower[2] < 0.0, "lower lip drops (-Z)");

        // 2. Verify exact dt-invariance across 30 Hz, 60 Hz, and 120 Hz over identical elapsed time (0.10 s).
        let run_rate = |hz: usize| -> (LipsyncFrame, f32) {
            let sr = 48_000u32;
            let entity = EntityHandle::new(5, 1);
            let mut analyzer = LipsyncAnalyzer::new();
            let window_samples = sr as usize / hz;
            // 240 Hz completes an exact integer number of cycles in 30/60/120 Hz windows (8/4/2 cycles).
            let signal = sine_wave(240.0, sr, window_samples, 0.55);
            let steps = hz / 10; // exact 0.10 seconds total
            let mut last = LipsyncFrame::default();
            for _ in 0..steps {
                last = analyzer.analyze_pcm_window(entity, &signal, sr);
            }
            // Now decay for an exact 0.10 seconds at the same tick rate.
            let empty = BTreeSet::new();
            let dt = 1.0 / hz as f32;
            for _ in 0..steps {
                let _ = analyzer.decay_silent_entities(&empty, dt);
            }
            // Read residual jaw height after decay via a zero-dt silent probe.
            let after_decay = analyzer.analyze_pcm_window_with_dt(entity, &[], sr, 0.0);
            (last, after_decay.jaw_open)
        };

        let (f30, d30) = run_rate(30);
        let (f60, d60) = run_rate(60);
        let (f120, d120) = run_rate(120);

        assert!((f30.jaw_open - f60.jaw_open).abs() < 1e-3, "30Hz={} vs 60Hz={}", f30.jaw_open, f60.jaw_open);
        assert!((f60.jaw_open - f120.jaw_open).abs() < 1e-3, "60Hz={} vs 120Hz={}", f60.jaw_open, f120.jaw_open);
        assert!((f30.lip_round - f120.lip_round).abs() < 1e-3);
        assert!((d30 - d60).abs() < 1e-3, "decay 30Hz={d30} vs 60Hz={d60}");
        assert!((d60 - d120).abs() < 1e-3, "decay 60Hz={d60} vs 120Hz={d120}");
    }

    #[test]
    fn virtual_radio_shuffle_and_audio_overrides_work_deterministically() {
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

        // Register a shuffled 6-track station and verify deterministic non-sequential bijection.
        let shuffle_tracks: Vec<RadioTrackSpec> = (0..6)
            .map(|i| RadioTrackSpec {
                id: format!("s{i}"),
                title: format!("Track {i}"),
                artist: "DJ".into(),
                source_path: format!("audio/s{i}.ogg"),
                duration_sec: 60.0,
                is_dj_intro: false,
            })
            .collect();
        let shuffle_spec = RadioStationSpec {
            id: "bayou_shuffle".into(),
            display_name: "Bayou Shuffle".into(),
            genre: "Mix".into(),
            frequency_mhz: 99.9,
            shuffle: true,
            tracks: shuffle_tracks,
        };
        radio.register_station(shuffle_spec.clone());
        assert!(radio.tune(Some("bayou_shuffle")));

        let mut visited = Vec::new();
        for i in 0..6 {
            let np = radio
                .now_playing(i as f64 * 60.0 + 5.0)
                .expect("shuffled track");
            visited.push(np.track_id);
        }
        let sequential: Vec<String> = (0..6).map(|i| format!("s{i}")).collect();
        assert_ne!(visited, sequential, "shuffle: true must permute playback order");
        let unique: BTreeSet<String> = visited.iter().cloned().collect();
        assert_eq!(unique.len(), 6, "shuffle permutation must visit every track once per cycle");

        // Same seed -> identical order; different seed -> deterministic permutation.
        let mut radio_same = VirtualRadioRegistry::with_seed(radio.shuffle_seed());
        radio_same.register_station(shuffle_spec.clone());
        assert_eq!(
            radio.playlist_order("bayou_shuffle"),
            radio_same.playlist_order("bayou_shuffle")
        );
        let mut radio_other = VirtualRadioRegistry::with_seed(0xDEAD_BEEF_CAFE_1234);
        radio_other.register_station(shuffle_spec);
        assert_ne!(
            radio.playlist_order("bayou_shuffle"),
            radio_other.playlist_order("bayou_shuffle")
        );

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
        let reg =
            AudioOverrideRegistry::from_pack_rules([("acme.sfx", std::slice::from_ref(&spec))]);
        let hit = reg
            .resolve("PTL_FIRE", Some("weapons_player"), 42)
            .expect("override matched case-insensitively");
        assert_eq!(hit.replacement_path, "audio/pistol_crack.wav");
        assert_eq!(hit.subtitle.as_deref(), Some("[Gunshot]"));
        assert!(reg.resolve("PTL_FIRE", Some("AMBIENT"), 42).is_none());
    }

    #[test]
    fn default_continuous_foley_bus_outputs_exact_silence_without_beds() {
        let sr = 48_000u32;
        let mut foley = ContinuousFoleyBus::new(sr);
        assert!(!foley.procedural_fallback_enabled());
        assert!(!foley.has_any_bed());

        // High modulation parameters with NO attached beds must stay completely inactive and silent!
        foley.set_target_params(VoiceParamUpdate {
            breath_rate_hz: 1.8,
            breath_depth: 1.0,
            whisper_gain: 1.0,
            friction_velocity_mps: 6.0,
            garment_roughness: 1.0,
            exertion: 1.0,
            arousal: 1.0,
        });
        assert!(
            !foley.is_active(),
            "default ContinuousFoleyBus without beds must report is_active() == false"
        );

        let mut mono = vec![0.42f32; 4800];
        foley.render_foley_into(&mut mono);
        assert!(
            mono.iter().all(|&s| s == 0.0),
            "default ContinuousFoleyBus with no beds must output exact 0.0 silence"
        );

        let mut stereo = vec![0.25f32; 960 * 2];
        foley.mix_foley_into_stereo(&mut stereo, 1.0, 1.0);
        assert!(
            stereo.iter().all(|&s| (s - 0.25).abs() == 0.0),
            "mix_foley_into_stereo must add exact 0.0 when no beds are attached"
        );

        // Attaching ONLY Breath bed keeps un-bedded Whisper/Friction layers at exact 0.0 silence.
        let breath_clip = AudioClipBuffer {
            sample_rate: sr,
            samples_mono: sine_wave(260.0, sr, 960, 0.7),
        };
        foley.attach_bed(FoleyBedKind::Breath, breath_clip);
        assert!(foley.has_any_bed());
        foley.set_target_params(VoiceParamUpdate {
            breath_rate_hz: 1.0,
            breath_depth: 0.0,
            whisper_gain: 1.0,
            friction_velocity_mps: 5.0,
            garment_roughness: 0.9,
            exertion: 0.8,
            arousal: 0.9,
        });
        // Flush any residual smoothed state, then verify un-bedded layers emit exact 0.0!
        let mut flush = vec![0.0f32; 12_000];
        foley.render_foley_into(&mut flush);
        let mut check = vec![1.0f32; 2400];
        foley.render_foley_into(&mut check);
        assert!(
            check.iter().all(|&s| s == 0.0),
            "un-bedded whisper/friction slots must remain exact 0.0 even when breath bed is attached"
        );

        // Clearing the breath bed returns to inactive exact silence.
        foley.clear_bed(FoleyBedKind::Breath);
        assert!(!foley.has_any_bed());
        assert!(!foley.is_active());
    }

    #[test]
    fn continuous_foley_bus_click_free_ramping_beds_and_zero_nan() {
        let sr = 48_000u32;
        let mut foley = ContinuousFoleyBus::new(sr);
        assert!(!foley.procedural_fallback_enabled());
        foley.set_procedural_fallback_enabled(true);
        assert!(foley.procedural_fallback_enabled());
        let mut buf = vec![0.0f32; 2400]; // 50 ms

        // Idle default outputs exact silence.
        foley.render_foley_into(&mut buf);
        assert!(buf.iter().all(|&s| s == 0.0));

        // Step change from 0 -> active breath + whisper + cloth friction: verify smooth tau=25ms ramp.
        foley.set_target_params(VoiceParamUpdate {
            breath_rate_hz: 0.8,
            breath_depth: 0.9,
            whisper_gain: 0.5,
            friction_velocity_mps: 2.5,
            garment_roughness: 0.7,
            exertion: 0.6,
            arousal: 0.4,
        });
        foley.render_foley_into(&mut buf);
        assert!(buf.iter().all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));

        // First sample must not jump discontinuously from 0.0 (click-free smoothing).
        assert!(
            buf[0].abs() < 0.02,
            "first sample after step change must ramp smoothly, got {}",
            buf[0]
        );
        // After 50 ms (2 * tau), smoothed breath_depth must be ~1 - exp(-2) ≈ 0.865 of 0.9 (~0.78).
        let expected_depth = 0.9 * (1.0 - (-0.050f32 / DEFAULT_FOLEY_SMOOTH_TAU_SEC).exp());
        assert!(
            (foley.current_params().breath_depth - expected_depth).abs() < 0.02,
            "expected tau=25ms smoothed depth ~{expected_depth}, got {}",
            foley.current_params().breath_depth
        );

        // Render enough frames to span a breath cycle and confirm audible energy.
        let mut long_buf = vec![0.0f32; 24_000];
        foley.render_foley_into(&mut long_buf);
        let peak = long_buf.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
        assert!(peak > 0.02, "procedural foley must emit audible signal, peak={peak}");

        // Attach a pack looping WAV bed to Friction and verify it renders cleanly without clicks/NaNs.
        let bed_clip = AudioClipBuffer {
            sample_rate: sr,
            samples_mono: sine_wave(500.0, sr, 480, 0.8),
        };
        foley.attach_bed(FoleyBedKind::Friction, bed_clip);
        assert!(foley.has_bed(FoleyBedKind::Friction));
        foley.render_foley_into(&mut buf);
        assert!(buf.iter().all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
        let bed_peak = buf.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
        assert!(bed_peak > 0.05);

        // Inject NaN / Inf parameters: must sanitize cleanly with zero NaN output.
        foley.set_target_params(VoiceParamUpdate {
            breath_rate_hz: f32::NAN,
            breath_depth: f32::INFINITY,
            whisper_gain: f32::NEG_INFINITY,
            friction_velocity_mps: f32::NAN,
            garment_roughness: f32::INFINITY,
            exertion: f32::NAN,
            arousal: f32::NEG_INFINITY,
        });
        foley.render_foley_into(&mut buf);
        assert!(buf.iter().all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
    }

    #[test]
    fn audio_engine_streaming_foley_and_bone_filtered_world_update_e2e() {
        let engine = AudioEngine::new_offline(48_000);
        let speaker = EntityHandle::new(21, 1);
        let bystander = EntityHandle::new(22, 1);
        let head_bone = resolve_bone_id("SKEL_Head");

        // Build a WorldSnapshot with multiple actors and bones, verify filtered AudioWorldUpdate
        // captures ONLY the tracked emitting entity + requested bone.
        let mut speaker_actor = make_actor(speaker, [1.0, 0.0, 0.0], 0, false);
        speaker_actor.bone_slice = (0, 1);
        let world = WorldSnapshot {
            player_handle: EntityHandle::new(1, 1),
            interior_id: 0,
            listener_transform: Some(TransformPod::IDENTITY),
            actors: vec![
                make_actor(EntityHandle::new(1, 1), [0.0; 3], 0, true),
                speaker_actor,
                make_actor(bystander, [10.0, 5.0, 0.0], 3, false),
            ],
            bones: vec![(
                head_bone,
                TransformPod {
                    position: [4.0, 0.0, 1.65],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                },
            )],
            ..WorldSnapshot::default()
        };

        let compact =
            AudioWorldUpdate::from_world_snapshot_for_targets(&world, &[(speaker, Some(head_bone))]);
        assert_eq!(compact.entities.len(), 1);
        assert_eq!(compact.entities[0].handle, speaker);
        assert_eq!(compact.bones, vec![(speaker, head_bone, [4.0, 0.0, 1.65])]);

        // Stream TTS + continuous foley through AudioEngine APIs.
        let vid = engine.play(AudioPlayRequest {
            clip: AudioClipBuffer {
                sample_rate: 48_000,
                samples_mono: Vec::new(),
            },
            bus: AudioBus::Voice,
            attachment: AudioAttachment::Entity {
                handle: speaker,
                bone_id: Some(head_bone),
                offset: [0.0; 3],
            },
            enable_lipsync: true,
            streaming: true,
            ..AudioPlayRequest::default()
        });
        assert_ne!(vid, 0);
        engine.sync_world(&world);
        engine.push_pcm_stream(vid, &sine_wave(220.0, 48_000, 960, 0.6));
        engine.set_foley_params(VoiceParamUpdate {
            breath_rate_hz: 0.5,
            breath_depth: 0.7,
            friction_velocity_mps: 1.5,
            garment_roughness: 0.5,
            exertion: 0.4,
            ..VoiceParamUpdate::default()
        });

        let (pcm, stats) = engine.render_offline_frames(960);
        assert_eq!(pcm.len(), 960 * 2);
        assert!(stats.peak_abs > 0.05);
        // Speaker head is at +X = 4.0 -> right channel energy must dominate left channel energy.
        let mut left_sq = 0.0f32;
        let mut right_sq = 0.0f32;
        for f in 0..960 {
            left_sq += pcm[f * 2] * pcm[f * 2];
            right_sq += pcm[f * 2 + 1] * pcm[f * 2 + 1];
        }
        assert!(right_sq > left_sq * 2.0, "right={right_sq} should exceed left={left_sq}");

        // Finish stream -> terminates cleanly on next mix pass; clearing foley returns to silence.
        engine.finish_pcm_stream(vid);
        let (_, after_finish) = engine.render_offline_frames(256);
        assert_eq!(after_finish.active_voices, 0);
    }
}
