use std::io::Cursor;

use lewton::inside_ogg::OggStreamReader;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum permitted raw audio file size decoded from disk or VFS (`32 MiB`).
pub const MAX_AUDIO_FILE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum decoded mono sample count permitted from compressed Ogg Vorbis streams (`~5.8 min @ 48 kHz`).
pub const MAX_DECODED_AUDIO_SAMPLES: usize = 16 * 1024 * 1024;

/// Supported audio container/stream formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioFormat {
    Wav,
    OggVorbis,
    RawPcm16,
    RawPcmF32,
}

/// Container codec detected inside an Ogg bitstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OggCodec {
    Vorbis,
    Opus,
    BacklotPcmFallback,
}

/// Parsed identification metadata from an Ogg Vorbis/Opus stream header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OggHeaderInfo {
    pub codec: OggCodec,
    pub channels: u8,
    pub sample_rate: u32,
}

/// Errors produced when parsing WAV, Ogg, or raw PCM audio streams.
#[derive(Debug, Error)]
pub enum AudioError {
    #[error("invalid WAV container: {0}")]
    InvalidWav(String),
    #[error("invalid Ogg stream: {0}")]
    InvalidOgg(String),
    #[error("unsupported audio format: {0}")]
    UnsupportedFormat(String),
    #[error("audio buffer exceeds maximum size of {max} bytes (got {size} bytes)")]
    TooLarge { size: usize, max: usize },
    #[error("audio I/O failure: {0}")]
    Io(#[from] std::io::Error),
}

/// Decoded mono `f32` audio samples (`[-1.0, 1.0]`) at `sample_rate` Hz.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioClipBuffer {
    pub sample_rate: u32,
    pub samples_mono: Vec<f32>,
}

impl AudioClipBuffer {
    /// Duration of this clip in seconds (`0.0` if empty or invalid sample rate).
    pub fn duration_sec(&self) -> f32 {
        if self.sample_rate == 0 || self.samples_mono.is_empty() {
            0.0
        } else {
            self.samples_mono.len() as f32 / self.sample_rate as f32
        }
    }

    /// Decode a WAV/RIFF buffer (PCM 8-bit unsigned, PCM 16-bit LE signed, or IEEE 32-bit float LE)
    /// into normalized mono `f32` samples.
    pub fn from_wav_bytes(bytes: &[u8]) -> Result<Self, AudioError> {
        if bytes.len() > MAX_AUDIO_FILE_BYTES {
            return Err(AudioError::TooLarge {
                size: bytes.len(),
                max: MAX_AUDIO_FILE_BYTES,
            });
        }
        if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(AudioError::InvalidWav(
                "missing RIFF/WAVE header magic".into(),
            ));
        }

        let mut audio_format: Option<u16> = None;
        let mut channels: Option<u16> = None;
        let mut sample_rate: Option<u32> = None;
        let mut bits_per_sample: Option<u16> = None;
        let mut data_slice: Option<&[u8]> = None;

        let mut offset = 12usize;
        while offset + 8 <= bytes.len() {
            let chunk_id = &bytes[offset..offset + 4];
            let chunk_size = u32::from_le_bytes([
                bytes[offset + 4],
                bytes[offset + 5],
                bytes[offset + 6],
                bytes[offset + 7],
            ]) as usize;
            let body_start = offset + 8;
            let body_end = body_start.saturating_add(chunk_size);
            if body_end > bytes.len() {
                return Err(AudioError::InvalidWav(format!(
                    "truncated chunk `{}`",
                    String::from_utf8_lossy(chunk_id)
                )));
            }
            let body = &bytes[body_start..body_end];
            if chunk_id == b"fmt " {
                if body.len() < 16 {
                    return Err(AudioError::InvalidWav("fmt chunk smaller than 16 bytes".into()));
                }
                audio_format = Some(u16::from_le_bytes([body[0], body[1]]));
                channels = Some(u16::from_le_bytes([body[2], body[3]]));
                sample_rate = Some(u32::from_le_bytes([body[4], body[5], body[6], body[7]]));
                bits_per_sample = Some(u16::from_le_bytes([body[14], body[15]]));
            } else if chunk_id == b"data" {
                data_slice = Some(body);
            }
            // RIFF chunks are word-aligned (padded to even byte boundary).
            offset = body_end + (chunk_size & 1);
        }

        let fmt_code = audio_format
            .ok_or_else(|| AudioError::InvalidWav("missing fmt chunk".into()))?;
        let ch = channels
            .filter(|&c| c > 0)
            .ok_or_else(|| AudioError::InvalidWav("missing or zero channel count".into()))?;
        let sr = sample_rate
            .filter(|&s| s > 0)
            .ok_or_else(|| AudioError::InvalidWav("missing or zero sample rate".into()))?;
        let bps = bits_per_sample
            .ok_or_else(|| AudioError::InvalidWav("missing bits_per_sample".into()))?;
        let raw_data =
            data_slice.ok_or_else(|| AudioError::InvalidWav("missing data chunk".into()))?;

        match (fmt_code, bps) {
            (1, 8) => {
                let frame_bytes = usize::from(ch);
                let frames = raw_data.len() / frame_bytes;
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let base = f * frame_bytes;
                    let mut sum = 0.0f32;
                    for c in 0..usize::from(ch) {
                        let s = (f32::from(raw_data[base + c]) - 128.0) / 128.0;
                        sum += s;
                    }
                    mono.push((sum / f32::from(ch)).clamp(-1.0, 1.0));
                }
                Ok(Self {
                    sample_rate: sr,
                    samples_mono: mono,
                })
            }
            (1, 16) => Self::from_pcm16_le(raw_data, sr, ch),
            (3, 32) => {
                let frame_bytes = usize::from(ch) * 4;
                let frames = raw_data.len() / frame_bytes;
                let mut floats = Vec::with_capacity(frames * usize::from(ch));
                for f in 0..(frames * usize::from(ch)) {
                    let b = f * 4;
                    floats.push(f32::from_le_bytes([
                        raw_data[b],
                        raw_data[b + 1],
                        raw_data[b + 2],
                        raw_data[b + 3],
                    ]));
                }
                Self::from_pcm_f32(&floats, sr, ch)
            }
            _ => Err(AudioError::UnsupportedFormat(format!(
                "unsupported WAV format={fmt_code} bits={bps}"
            ))),
        }
    }

    /// Encode mono `f32` samples (`[-1.0, 1.0]`) into a standard RIFF/WAVE PCM16 LE byte vector.
    pub fn encode_wav_pcm16_mono(samples: &[f32], sample_rate: u32) -> Vec<u8> {
        let sr = sample_rate.max(1);
        let data_bytes = (samples.len() * 2) as u32;
        let riff_size = 36u32.saturating_add(data_bytes);
        let mut out = Vec::with_capacity(44 + data_bytes as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_size.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk length
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM = 1
        out.extend_from_slice(&1u16.to_le_bytes()); // channels = 1
        out.extend_from_slice(&sr.to_le_bytes());
        out.extend_from_slice(&(sr * 2).to_le_bytes()); // byte_rate
        out.extend_from_slice(&2u16.to_le_bytes()); // block_align
        out.extend_from_slice(&16u16.to_le_bytes()); // bits_per_sample
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());
        for &s in samples {
            let clamped = if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let q = (clamped * 32767.0).round() as i16;
            out.extend_from_slice(&q.to_le_bytes());
        }
        out
    }

    /// Validate an Ogg capture page header and extract Vorbis or Opus identification metadata.
    pub fn parse_ogg_header(bytes: &[u8]) -> Result<OggHeaderInfo, AudioError> {
        if bytes.len() > MAX_AUDIO_FILE_BYTES {
            return Err(AudioError::TooLarge {
                size: bytes.len(),
                max: MAX_AUDIO_FILE_BYTES,
            });
        }
        if bytes.len() < 28 || &bytes[0..4] != b"OggS" {
            return Err(AudioError::InvalidOgg("missing OggS capture pattern".into()));
        }
        let seg_count = usize::from(bytes[26]);
        let payload_start = 27 + seg_count;
        if payload_start > bytes.len() {
            return Err(AudioError::InvalidOgg("truncated Ogg segment table".into()));
        }
        let payload = &bytes[payload_start..];
        if payload.len() >= 16 && &payload[0..7] == b"\x01vorbis" {
            let channels = payload[11];
            let sample_rate =
                u32::from_le_bytes([payload[12], payload[13], payload[14], payload[15]]);
            if channels == 0 || sample_rate == 0 {
                return Err(AudioError::InvalidOgg(
                    "vorbis header has zero channels or sample rate".into(),
                ));
            }
            return Ok(OggHeaderInfo {
                codec: OggCodec::Vorbis,
                channels,
                sample_rate,
            });
        }
        if payload.len() >= 16 && &payload[0..8] == b"OpusHead" {
            let channels = payload[9];
            let sample_rate =
                u32::from_le_bytes([payload[12], payload[13], payload[14], payload[15]]);
            if channels == 0 {
                return Err(AudioError::InvalidOgg(
                    "opus header has zero channels".into(),
                ));
            }
            return Ok(OggHeaderInfo {
                codec: OggCodec::Opus,
                channels,
                sample_rate: if sample_rate == 0 { 48_000 } else { sample_rate },
            });
        }
        if payload.len() >= 12 && &payload[0..6] == b"BLPCM1" {
            let channels = payload[6];
            let sample_rate =
                u32::from_le_bytes([payload[8], payload[9], payload[10], payload[11]]);
            if channels == 0 || sample_rate == 0 {
                return Err(AudioError::InvalidOgg(
                    "BLPCM1 fallback header has zero channels or sample rate".into(),
                ));
            }
            return Ok(OggHeaderInfo {
                codec: OggCodec::BacklotPcmFallback,
                channels,
                sample_rate,
            });
        }
        Err(AudioError::UnsupportedFormat(
            "unknown Ogg codec header (expected vorbis, OpusHead, or BLPCM1)".into(),
        ))
    }

    /// Decode a standard Ogg Vorbis bitstream into normalized mono `f32` samples using pure-Rust `lewton`.
    pub fn from_ogg_vorbis_bytes(bytes: &[u8]) -> Result<Self, AudioError> {
        if bytes.len() > MAX_AUDIO_FILE_BYTES {
            return Err(AudioError::TooLarge {
                size: bytes.len(),
                max: MAX_AUDIO_FILE_BYTES,
            });
        }
        let mut reader = OggStreamReader::new(Cursor::new(bytes))
            .map_err(|err| AudioError::InvalidOgg(format!("vorbis header decode failed: {err}")))?;
        let sample_rate = reader.ident_hdr.audio_sample_rate;
        let channels = usize::from(reader.ident_hdr.audio_channels);
        if sample_rate == 0 || channels == 0 {
            return Err(AudioError::InvalidOgg(
                "vorbis stream declared zero sample_rate or channels".into(),
            ));
        }

        let mut samples_mono = Vec::new();
        while let Some(planar) = reader
            .read_dec_packet_generic::<Vec<Vec<f32>>>()
            .map_err(|err| AudioError::InvalidOgg(format!("vorbis packet decode failed: {err}")))?
        {
            if planar.is_empty() {
                continue;
            }
            let packet_frames = planar[0].len();
            if packet_frames == 0 {
                continue;
            }
            if samples_mono.len().saturating_add(packet_frames) > MAX_DECODED_AUDIO_SAMPLES {
                return Err(AudioError::TooLarge {
                    size: samples_mono
                        .len()
                        .saturating_add(packet_frames)
                        .saturating_mul(4),
                    max: MAX_DECODED_AUDIO_SAMPLES.saturating_mul(4),
                });
            }
            let ch_count = planar.len();
            let inv_ch = (ch_count as f32).recip();
            samples_mono.reserve(packet_frames);
            for frame_idx in 0..packet_frames {
                let mut sum = 0.0f32;
                for ch in &planar {
                    if let Some(&s) = ch.get(frame_idx) {
                        if s.is_finite() {
                            sum += s;
                        }
                    }
                }
                samples_mono.push((sum * inv_ch).clamp(-1.0, 1.0));
            }
        }

        Ok(Self {
            sample_rate,
            samples_mono,
        })
    }

    /// Decode WAV (`u8`/`i16`/`f32`), Ogg Vorbis (pure-Rust `lewton`), or Backlot `BLPCM1`
    /// PCM-in-Ogg fallback. Ogg Opus returns a clean `UnsupportedFormat`.
    pub fn from_ogg_or_pcm_fallback(bytes: &[u8]) -> Result<Self, AudioError> {
        if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
            return Self::from_wav_bytes(bytes);
        }
        let info = Self::parse_ogg_header(bytes)?;
        match info.codec {
            OggCodec::BacklotPcmFallback => {
                let seg_count = usize::from(bytes[26]);
                let payload = &bytes[27 + seg_count..];
                if payload.len() < 12 {
                    return Err(AudioError::InvalidOgg("truncated BLPCM1 payload".into()));
                }
                Self::from_pcm16_le(&payload[12..], info.sample_rate, u16::from(info.channels))
            }
            OggCodec::Vorbis => Self::from_ogg_vorbis_bytes(bytes),
            OggCodec::Opus => Err(AudioError::UnsupportedFormat(format!(
                "valid {:?} Ogg stream ({} ch @ {} Hz) requires Opus codec decoder",
                info.codec, info.channels, info.sample_rate
            ))),
        }
    }

    /// Decode interleaved signed 16-bit LE PCM samples into normalized mono `f32`.
    pub fn from_pcm16_le(
        bytes: &[u8],
        sample_rate: u32,
        channels: u16,
    ) -> Result<Self, AudioError> {
        if bytes.len() > MAX_AUDIO_FILE_BYTES {
            return Err(AudioError::TooLarge {
                size: bytes.len(),
                max: MAX_AUDIO_FILE_BYTES,
            });
        }
        if sample_rate == 0 || channels == 0 {
            return Err(AudioError::InvalidWav(
                "sample_rate and channels must be non-zero".into(),
            ));
        }
        let frame_bytes = usize::from(channels) * 2;
        let frames = bytes.len() / frame_bytes;
        let mut mono = Vec::with_capacity(frames);
        for f in 0..frames {
            let base = f * frame_bytes;
            let mut sum = 0.0f32;
            for c in 0..usize::from(channels) {
                let off = base + c * 2;
                let s = i16::from_le_bytes([bytes[off], bytes[off + 1]]);
                sum += f32::from(s) / 32768.0;
            }
            mono.push((sum / f32::from(channels)).clamp(-1.0, 1.0));
        }
        Ok(Self {
            sample_rate,
            samples_mono: mono,
        })
    }

    /// Downmix interleaved `f32` PCM samples into normalized mono `f32`.
    pub fn from_pcm_f32(
        samples: &[f32],
        sample_rate: u32,
        channels: u16,
    ) -> Result<Self, AudioError> {
        if samples.len().saturating_mul(4) > MAX_AUDIO_FILE_BYTES {
            return Err(AudioError::TooLarge {
                size: samples.len().saturating_mul(4),
                max: MAX_AUDIO_FILE_BYTES,
            });
        }
        if sample_rate == 0 || channels == 0 {
            return Err(AudioError::InvalidWav(
                "sample_rate and channels must be non-zero".into(),
            ));
        }
        let ch = usize::from(channels);
        let frames = samples.len() / ch;
        let mut mono = Vec::with_capacity(frames);
        for f in 0..frames {
            let base = f * ch;
            let mut sum = 0.0f32;
            for c in 0..ch {
                let s = samples[base + c];
                if s.is_finite() {
                    sum += s;
                }
            }
            mono.push((sum / channels as f32).clamp(-1.0, 1.0));
        }
        Ok(Self {
            sample_rate,
            samples_mono: mono,
        })
    }
}
