use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::{BitOr, BitOrAssign};
use std::path::Path;
use std::sync::Arc;

use backlot_bridge::{
    bone_name_to_id,
    bones::{SKEL_PELVIS, SKEL_ROOT},
    canonical_bone_children, is_canonical_biped_bone, resolve_bone_id, BonePoseOverride,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{manifest::BoneMaskSpec, snapshot::ManifestSnapshot};

pub const BCLIP_MAGIC: [u8; 4] = *b"BCLP";
pub const BCLIP_VERSION: u16 = 1;
pub const BCLIP_HEADER_BYTES: usize = 32;
pub const BCLIP_TRAILER_BYTES: usize = 8;
pub const MAX_BCLIP_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_BCLIP_FRAMES: u32 = 18_000;
pub const MAX_BCLIP_BONES: u16 = 256;
pub const MAX_BCLIP_MARKERS: u16 = 512;
pub const MAX_MARKER_NAME_BYTES: usize = 128;

const FNV1A_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV1A_PRIME: u64 = 0x00000100000001b3;

/// Compute 64-bit FNV-1a hash over `data`.
pub fn fnv1a_64(data: &[u8]) -> u64 {
    let mut h = FNV1A_OFFSET_BASIS;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(FNV1A_PRIME);
    }
    h
}

/// Bitflags for a `.bclip` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct BclipFlags(u16);

impl BclipFlags {
    pub const LOOPING: Self = Self(1 << 0);
    pub const HAS_ROOT_MOTION: Self = Self(1 << 1);
    pub const ADDITIVE: Self = Self(1 << 2);
    /// Rotations in this `.bclip` are normalized to Backlot's Canonical T-Pose Reference
    /// (`L arm = +X`, `R arm = -X`, `legs = -Z`), matching Blender exporter & live RAGE retargeting.
    pub const TPOSE_REFERENCE: Self = Self(1 << 3);

    pub const fn empty() -> Self {
        Self(0)
    }

    pub const fn from_bits_truncate(bits: u16) -> Self {
        Self(
            bits & (Self::LOOPING.0
                | Self::HAS_ROOT_MOTION.0
                | Self::ADDITIVE.0
                | Self::TPOSE_REFERENCE.0),
        )
    }

    pub const fn from_bits_raw(bits: u16) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u16 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

impl BitOr for BclipFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for BclipFlags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BclipHeader {
    pub version: u16,
    pub flags: BclipFlags,
    pub fps: u16,
    pub bone_count: u16,
    pub frame_count: u32,
    pub marker_count: u16,
    /// Optional author pelvis rest height in millimeters (`300..=2000`), `0` when unspecified
    /// (preserving 100% wire compatibility with legacy `.bclip` headers).
    pub reserved: u16,
    pub duration_ms: u32,
    pub clip_id_hash: u64,
}

impl BclipHeader {
    /// Returns the authored pelvis rest height in millimeters if present and in `[300, 2000]`.
    #[inline]
    pub const fn source_pelvis_height_mm(&self) -> Option<u16> {
        if self.reserved >= 300 && self.reserved <= 2000 {
            Some(self.reserved)
        } else {
            None
        }
    }

    /// Encode the authored pelvis rest height in millimeters into `reserved` (`0` clears it).
    #[inline]
    pub fn set_source_pelvis_height_mm(&mut self, height_mm: u16) {
        self.reserved = if height_mm == 0 {
            0
        } else {
            height_mm.clamp(300, 2000)
        };
    }
}

/// Proportionally scale an authored `SKEL_Pelvis` local translation `[x, y, z]` from the
/// clip's `source_pelvis_height_mm` to the target ped's `target_pelvis_height_mm`.
///
/// Legacy clips with `source_pelvis_height_mm == None` (or `target_pelvis_height_mm == 0`)
/// return `translation_m` unchanged (`1.0x`). Scale is clamped to `[0.65, 1.45]`.
#[inline]
pub fn scale_pelvis_translation_for_metrics(
    translation_m: [f32; 3],
    source_pelvis_height_mm: Option<u16>,
    target_pelvis_height_mm: u16,
) -> [f32; 3] {
    let Some(src_mm) = source_pelvis_height_mm else {
        return translation_m;
    };
    if src_mm == 0 || target_pelvis_height_mm == 0 {
        return translation_m;
    }
    let scale = (target_pelvis_height_mm as f32 / src_mm as f32).clamp(0.65, 1.45);
    [
        translation_m[0] * scale,
        translation_m[1] * scale,
        translation_m[2] * scale,
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BclipTrack {
    pub bone_id: u16,
    /// Per-frame local translation in meters `[x, y, z]`.
    pub translations: Option<Vec<[f32; 3]>>,
    /// Per-frame local rotation quaternion `[qx, qy, qz, qw]`.
    pub rotations: Option<Vec<[f32; 4]>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u16)]
pub enum BclipMarkerKind {
    Event = 0,
    AudioCue = 1,
    Hit = 2,
    Parry = 3,
    PropAttach = 4,
}

impl BclipMarkerKind {
    pub fn from_u16(value: u16) -> Result<Self, BclipError> {
        match value {
            0 => Ok(Self::Event),
            1 => Ok(Self::AudioCue),
            2 => Ok(Self::Hit),
            3 => Ok(Self::Parry),
            4 => Ok(Self::PropAttach),
            other => Err(BclipError::InvalidMarkerKind(other)),
        }
    }

    pub const fn as_u16(self) -> u16 {
        self as u16
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BclipMarker {
    pub time_ms: u32,
    pub kind: BclipMarkerKind,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RootMotionSample {
    /// Per-frame root displacement in meters `[dx, dy, dz]`.
    pub delta_m: [f32; 3],
    /// Per-frame root yaw delta in degrees.
    pub delta_yaw_deg: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SampledClipPose {
    pub time_sec: f32,
    pub normalized_phase: f32,
    pub bone_poses: Vec<BonePoseOverride>,
    pub root_motion_delta: Option<RootMotionSample>,
}

#[derive(Debug, Error)]
pub enum BclipError {
    #[error("I/O error reading bclip: {0}")]
    Io(#[from] std::io::Error),
    #[error("bclip size {len} bytes exceeds maximum {max} bytes")]
    Oversized { len: usize, max: usize },
    #[error("bclip size {len} bytes is smaller than minimum {min} bytes")]
    TooShort { len: usize, min: usize },
    #[error("invalid bclip magic {0:?} (expected BCLP)")]
    InvalidMagic([u8; 4]),
    #[error("unsupported bclip version {0} (expected 1)")]
    UnsupportedVersion(u16),
    #[error("bclip checksum mismatch: expected {expected:#018x}, got {actual:#018x}")]
    ChecksumMismatch { expected: u64, actual: u64 },
    #[error("invalid bclip header: {0}")]
    InvalidHeader(String),
    #[error("truncated bclip payload while reading {0}")]
    Truncated(&'static str),
    #[error("invalid bclip marker kind {0}")]
    InvalidMarkerKind(u16),
    #[error("bclip marker name length {len} exceeds maximum {max} bytes")]
    MarkerNameTooLong { len: usize, max: usize },
    #[error("bclip marker name is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),
    #[error("integer overflow while decoding or encoding bclip")]
    IntegerOverflow,
    #[error("unexpected {0} trailing bytes before bclip trailer")]
    TrailingBytes(usize),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bclip {
    pub header: BclipHeader,
    pub tracks: Vec<BclipTrack>,
    pub root_motion: Option<Vec<RootMotionSample>>,
    pub markers: Vec<BclipMarker>,
}

impl Bclip {
    /// Load and validate a `.bclip` file from disk, enforcing `MAX_BCLIP_BYTES`.
    pub fn load_from_file(path: &Path) -> Result<Self, BclipError> {
        let meta = std::fs::metadata(path)?;
        if meta.len() as usize > MAX_BCLIP_BYTES {
            return Err(BclipError::Oversized {
                len: meta.len() as usize,
                max: MAX_BCLIP_BYTES,
            });
        }
        let bytes = std::fs::read(path)?;
        Self::from_bytes(&bytes)
    }

    /// Decode and validate a canonical `BCLP` v1 binary buffer.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, BclipError> {
        if bytes.len() > MAX_BCLIP_BYTES {
            return Err(BclipError::Oversized {
                len: bytes.len(),
                max: MAX_BCLIP_BYTES,
            });
        }
        let min_len = BCLIP_HEADER_BYTES + BCLIP_TRAILER_BYTES;
        if bytes.len() < min_len {
            return Err(BclipError::TooShort {
                len: bytes.len(),
                min: min_len,
            });
        }

        let payload_end = bytes.len() - BCLIP_TRAILER_BYTES;
        let expected_checksum = read_u64_le(bytes, payload_end)?;
        let actual_checksum = fnv1a_64(&bytes[..payload_end]);
        if expected_checksum != actual_checksum {
            return Err(BclipError::ChecksumMismatch {
                expected: expected_checksum,
                actual: actual_checksum,
            });
        }

        let magic: [u8; 4] = bytes[0..4]
            .try_into()
            .map_err(|_| BclipError::Truncated("magic"))?;
        if magic != BCLIP_MAGIC {
            return Err(BclipError::InvalidMagic(magic));
        }

        let version = read_u16_le(bytes, 4)?;
        if version != BCLIP_VERSION {
            return Err(BclipError::UnsupportedVersion(version));
        }

        let flags = BclipFlags::from_bits_raw(read_u16_le(bytes, 6)?);
        let fps = read_u16_le(bytes, 8)?;
        if !(1..=240).contains(&fps) {
            return Err(BclipError::InvalidHeader(format!(
                "fps {fps} out of range 1..=240"
            )));
        }

        let bone_count = read_u16_le(bytes, 10)?;
        if bone_count > MAX_BCLIP_BONES {
            return Err(BclipError::InvalidHeader(format!(
                "bone_count {bone_count} exceeds {MAX_BCLIP_BONES}"
            )));
        }

        let frame_count = read_u32_le(bytes, 12)?;
        if !(1..=MAX_BCLIP_FRAMES).contains(&frame_count) {
            return Err(BclipError::InvalidHeader(format!(
                "frame_count {frame_count} out of range 1..={MAX_BCLIP_FRAMES}"
            )));
        }

        let marker_count = read_u16_le(bytes, 16)?;
        if marker_count > MAX_BCLIP_MARKERS {
            return Err(BclipError::InvalidHeader(format!(
                "marker_count {marker_count} exceeds {MAX_BCLIP_MARKERS}"
            )));
        }

        let reserved = read_u16_le(bytes, 18)?;
        let duration_ms = read_u32_le(bytes, 20)?;
        let clip_id_hash = read_u64_le(bytes, 24)?;

        let header = BclipHeader {
            version,
            flags,
            fps,
            bone_count,
            frame_count,
            marker_count,
            reserved,
            duration_ms,
            clip_id_hash,
        };

        let payload = &bytes[..payload_end];
        let mut cursor = BCLIP_HEADER_BYTES;

        // Bone Track Descriptors (bone_count * 4 bytes)
        let desc_bytes = (bone_count as usize)
            .checked_mul(4)
            .ok_or(BclipError::IntegerOverflow)?;
        let desc_end = cursor
            .checked_add(desc_bytes)
            .ok_or(BclipError::IntegerOverflow)?;
        if desc_end > payload.len() {
            return Err(BclipError::Truncated("track descriptors"));
        }

        let mut descriptors = Vec::with_capacity(bone_count as usize);
        for _ in 0..bone_count {
            let bone_id = read_u16_le(payload, cursor)?;
            let track_flags = read_u16_le(payload, cursor + 2)?;
            cursor += 4;
            descriptors.push((bone_id, track_flags));
        }

        let frames = frame_count as usize;
        let mut tracks = Vec::with_capacity(descriptors.len());
        for (bone_id, track_flags) in descriptors {
            let has_translation = (track_flags & 1) != 0;
            let has_rotation = (track_flags & 2) != 0;

            let translations = if has_translation {
                let sample_bytes = frames
                    .checked_mul(6)
                    .ok_or(BclipError::IntegerOverflow)?;
                let end = cursor
                    .checked_add(sample_bytes)
                    .ok_or(BclipError::IntegerOverflow)?;
                if end > payload.len() {
                    return Err(BclipError::Truncated("translation samples"));
                }
                let mut vec = Vec::with_capacity(frames);
                for _ in 0..frames {
                    let tx = read_i16_le(payload, cursor)? as f32 / 2000.0;
                    let ty = read_i16_le(payload, cursor + 2)? as f32 / 2000.0;
                    let tz = read_i16_le(payload, cursor + 4)? as f32 / 2000.0;
                    cursor += 6;
                    vec.push([tx, ty, tz]);
                }
                Some(vec)
            } else {
                None
            };

            let rotations = if has_rotation {
                let sample_bytes = frames
                    .checked_mul(8)
                    .ok_or(BclipError::IntegerOverflow)?;
                let end = cursor
                    .checked_add(sample_bytes)
                    .ok_or(BclipError::IntegerOverflow)?;
                if end > payload.len() {
                    return Err(BclipError::Truncated("rotation samples"));
                }
                let mut vec = Vec::with_capacity(frames);
                for _ in 0..frames {
                    let qx = read_i16_le(payload, cursor)? as f32 / 32767.0;
                    let qy = read_i16_le(payload, cursor + 2)? as f32 / 32767.0;
                    let qz = read_i16_le(payload, cursor + 4)? as f32 / 32767.0;
                    let qw = read_i16_le(payload, cursor + 6)? as f32 / 32767.0;
                    cursor += 8;
                    let q = Quat::from_xyzw(qx, qy, qz, qw);
                    let norm = if q.length_squared() > 1e-10 {
                        q.normalize()
                    } else {
                        Quat::IDENTITY
                    };
                    vec.push(norm.to_array());
                }
                Some(vec)
            } else {
                None
            };

            tracks.push(BclipTrack {
                bone_id,
                translations,
                rotations,
            });
        }

        // Root Motion Table (only if flags & 2 != 0)
        let root_motion = if flags.contains(BclipFlags::HAS_ROOT_MOTION) {
            let rm_bytes = frames
                .checked_mul(8)
                .ok_or(BclipError::IntegerOverflow)?;
            let end = cursor
                .checked_add(rm_bytes)
                .ok_or(BclipError::IntegerOverflow)?;
            if end > payload.len() {
                return Err(BclipError::Truncated("root motion table"));
            }
            let mut vec = Vec::with_capacity(frames);
            for _ in 0..frames {
                let dx = read_i16_le(payload, cursor)? as f32 / 2000.0;
                let dy = read_i16_le(payload, cursor + 2)? as f32 / 2000.0;
                let dz = read_i16_le(payload, cursor + 4)? as f32 / 2000.0;
                let dyaw = read_i16_le(payload, cursor + 6)? as f32 / 100.0;
                cursor += 8;
                vec.push(RootMotionSample {
                    delta_m: [dx, dy, dz],
                    delta_yaw_deg: dyaw,
                });
            }
            Some(vec)
        } else {
            None
        };

        // Marker Table
        let mut markers = Vec::with_capacity(marker_count as usize);
        for _ in 0..marker_count {
            let entry_end = cursor.checked_add(8).ok_or(BclipError::IntegerOverflow)?;
            if entry_end > payload.len() {
                return Err(BclipError::Truncated("marker entry"));
            }
            let time_ms = read_u32_le(payload, cursor)?;
            let kind = BclipMarkerKind::from_u16(read_u16_le(payload, cursor + 4)?)?;
            let name_len = read_u16_le(payload, cursor + 6)? as usize;
            cursor += 8;

            if name_len > MAX_MARKER_NAME_BYTES {
                return Err(BclipError::MarkerNameTooLong {
                    len: name_len,
                    max: MAX_MARKER_NAME_BYTES,
                });
            }
            let name_end = cursor
                .checked_add(name_len)
                .ok_or(BclipError::IntegerOverflow)?;
            if name_end > payload.len() {
                return Err(BclipError::Truncated("marker name"));
            }
            let name = std::str::from_utf8(&payload[cursor..name_end])?.to_string();
            cursor = name_end;

            markers.push(BclipMarker {
                time_ms,
                kind,
                name,
            });
        }

        if cursor != payload.len() {
            return Err(BclipError::TrailingBytes(payload.len() - cursor));
        }

        Ok(Self {
            header,
            tracks,
            root_motion,
            markers,
        })
    }

    /// Validate track & root-motion sample counts and encode this clip into canonical `BCLP` v1
    /// binary bytes with FNV-1a 64-bit trailer.
    pub fn try_to_bytes(&self) -> Result<Vec<u8>, BclipError> {
        let frame_count = self.header.frame_count;
        if !(1..=MAX_BCLIP_FRAMES).contains(&frame_count) {
            return Err(BclipError::InvalidHeader(format!(
                "frame_count {frame_count} out of range 1..={MAX_BCLIP_FRAMES}"
            )));
        }
        if !(1..=240).contains(&self.header.fps) {
            return Err(BclipError::InvalidHeader(format!(
                "fps {} out of range 1..=240",
                self.header.fps
            )));
        }
        if self.tracks.len() > MAX_BCLIP_BONES as usize {
            return Err(BclipError::InvalidHeader(format!(
                "bone_count {} exceeds {MAX_BCLIP_BONES}",
                self.tracks.len()
            )));
        }
        if self.markers.len() > MAX_BCLIP_MARKERS as usize {
            return Err(BclipError::InvalidHeader(format!(
                "marker_count {} exceeds {MAX_BCLIP_MARKERS}",
                self.markers.len()
            )));
        }
        let expected_frames = frame_count as usize;
        for track in &self.tracks {
            if let Some(translations) = &track.translations {
                if translations.len() != expected_frames {
                    return Err(BclipError::InvalidHeader(format!(
                        "track bone {} translations len {} != frame_count {expected_frames}",
                        track.bone_id,
                        translations.len()
                    )));
                }
            }
            if let Some(rotations) = &track.rotations {
                if rotations.len() != expected_frames {
                    return Err(BclipError::InvalidHeader(format!(
                        "track bone {} rotations len {} != frame_count {expected_frames}",
                        track.bone_id,
                        rotations.len()
                    )));
                }
            }
        }
        if let Some(rm) = &self.root_motion {
            if rm.len() != expected_frames {
                return Err(BclipError::InvalidHeader(format!(
                    "root_motion len {} != frame_count {expected_frames}",
                    rm.len()
                )));
            }
        }

        let mut flags = self.header.flags;
        if self.root_motion.is_some() {
            flags |= BclipFlags::HAS_ROOT_MOTION;
        } else {
            flags = BclipFlags::from_bits_raw(flags.bits() & !BclipFlags::HAS_ROOT_MOTION.bits());
        }
        let bone_count = self.tracks.len() as u16;
        let marker_count = self.markers.len() as u16;

        let mut buf = Vec::with_capacity(BCLIP_HEADER_BYTES + self.tracks.len() * 64);
        buf.extend_from_slice(&BCLIP_MAGIC);
        buf.extend_from_slice(&BCLIP_VERSION.to_le_bytes());
        buf.extend_from_slice(&flags.bits().to_le_bytes());
        buf.extend_from_slice(&self.header.fps.to_le_bytes());
        buf.extend_from_slice(&bone_count.to_le_bytes());
        buf.extend_from_slice(&frame_count.to_le_bytes());
        buf.extend_from_slice(&marker_count.to_le_bytes());
        buf.extend_from_slice(&self.header.reserved.to_le_bytes());
        buf.extend_from_slice(&self.header.duration_ms.to_le_bytes());
        buf.extend_from_slice(&self.header.clip_id_hash.to_le_bytes());

        for track in &self.tracks {
            let track_flags: u16 =
                (u16::from(track.translations.is_some())) | (u16::from(track.rotations.is_some()) << 1);
            buf.extend_from_slice(&track.bone_id.to_le_bytes());
            buf.extend_from_slice(&track_flags.to_le_bytes());
        }

        for track in &self.tracks {
            if let Some(translations) = &track.translations {
                for &[tx, ty, tz] in translations {
                    buf.extend_from_slice(&quantize_half_mm(tx).to_le_bytes());
                    buf.extend_from_slice(&quantize_half_mm(ty).to_le_bytes());
                    buf.extend_from_slice(&quantize_half_mm(tz).to_le_bytes());
                }
            }
            if let Some(rotations) = &track.rotations {
                for &[qx, qy, qz, qw] in rotations {
                    let q = Quat::from_xyzw(qx, qy, qz, qw);
                    let n = if q.length_squared() > 1e-12 {
                        q.normalize()
                    } else {
                        Quat::IDENTITY
                    };
                    buf.extend_from_slice(&quantize_quat_i16(n.x).to_le_bytes());
                    buf.extend_from_slice(&quantize_quat_i16(n.y).to_le_bytes());
                    buf.extend_from_slice(&quantize_quat_i16(n.z).to_le_bytes());
                    buf.extend_from_slice(&quantize_quat_i16(n.w).to_le_bytes());
                }
            }
        }

        if let Some(rm) = &self.root_motion {
            for sample in rm {
                buf.extend_from_slice(&quantize_half_mm(sample.delta_m[0]).to_le_bytes());
                buf.extend_from_slice(&quantize_half_mm(sample.delta_m[1]).to_le_bytes());
                buf.extend_from_slice(&quantize_half_mm(sample.delta_m[2]).to_le_bytes());
                buf.extend_from_slice(&quantize_centideg(sample.delta_yaw_deg).to_le_bytes());
            }
        }

        for marker in &self.markers {
            let name_bytes = marker.name.as_bytes();
            let capped_len = name_bytes.len().min(MAX_MARKER_NAME_BYTES);
            buf.extend_from_slice(&marker.time_ms.to_le_bytes());
            buf.extend_from_slice(&marker.kind.as_u16().to_le_bytes());
            buf.extend_from_slice(&(capped_len as u16).to_le_bytes());
            buf.extend_from_slice(&name_bytes[..capped_len]);
        }

        let checksum = fnv1a_64(&buf);
        buf.extend_from_slice(&checksum.to_le_bytes());
        Ok(buf)
    }

    /// Encode this clip into canonical `BCLP` v1 binary bytes with FNV-1a 64-bit trailer.
    ///
    /// Panics if track/root-motion sample counts do not match `header.frame_count` or header
    /// bounds are violated; use [`Self::try_to_bytes`] for fallible encoding.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.try_to_bytes()
            .expect("Bclip::to_bytes: invalid track/root_motion lengths or header metadata")
    }

    /// Total playback duration in seconds inferred from header metadata or frame count.
    pub fn duration_sec(&self) -> f32 {
        let frames = self.header.frame_count as usize;
        let fps = self.header.fps.max(1) as f32;
        let looping = self.header.flags.contains(BclipFlags::LOOPING);
        if self.header.duration_ms > 0 {
            self.header.duration_ms as f32 / 1000.0
        } else if frames > 1 {
            if looping {
                frames as f32 / fps
            } else {
                (frames - 1) as f32 / fps
            }
        } else {
            0.0
        }
    }

    /// Sample the clip at `time_sec`, interpolating translations linearly and rotations via
    /// shortest-path slerp, wrapping around duration when `BclipFlags::LOOPING` is set.
    pub fn sample(&self, time_sec: f32) -> SampledClipPose {
        self.sample_with_looping(time_sec, self.header.flags.contains(BclipFlags::LOOPING))
    }

    /// Sample the clip at `time_sec` with an explicit `looping` override.
    pub fn sample_with_looping(&self, time_sec: f32, looping: bool) -> SampledClipPose {
        let frames = self.header.frame_count as usize;
        let fps = self.header.fps.max(1) as f32;
        let dur_sec = if self.header.duration_ms > 0 {
            self.header.duration_ms as f32 / 1000.0
        } else if frames > 1 {
            if looping {
                frames as f32 / fps
            } else {
                (frames - 1) as f32 / fps
            }
        } else {
            0.0
        };

        let safe_time = if time_sec.is_finite() { time_sec } else { 0.0 };

        let wrapped_time = if dur_sec > 0.0 {
            if looping {
                safe_time.rem_euclid(dur_sec)
            } else {
                safe_time.clamp(0.0, dur_sec)
            }
        } else {
            0.0
        };

        let normalized_phase = if dur_sec > 0.0 {
            (wrapped_time / dur_sec).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let (f0, f1, alpha) = if frames <= 1 || dur_sec <= 0.0 {
            (0usize, 0usize, 0.0f32)
        } else if looping {
            // Distinguish duplicate-end-frame loops (`dur_sec ≈ (frames - 1) / fps`) from
            // wrap-segment loops (`dur_sec ≈ frames / fps`) and scale by `normalized_phase`
            // so slight `duration_ms` rounding never causes a flat-hold or premature wrap.
            let wrap_last_to_first = dur_sec * fps > (frames - 1) as f32 + 0.5;
            let span = if wrap_last_to_first {
                frames as f32
            } else {
                (frames - 1) as f32
            };
            let frame_pos = (normalized_phase * span).clamp(0.0, span);
            let idx0 = (frame_pos.floor() as usize).min(frames - 1);
            let idx1 = if wrap_last_to_first {
                if idx0 + 1 < frames {
                    idx0 + 1
                } else {
                    0
                }
            } else {
                (idx0 + 1).min(frames - 1)
            };
            let a = (frame_pos - idx0 as f32).clamp(0.0, 1.0);
            (idx0, idx1, a)
        } else {
            let span = (frames - 1) as f32;
            let frame_pos = (normalized_phase * span).clamp(0.0, span);
            let idx0 = (frame_pos.floor() as usize).min(frames - 1);
            let idx1 = (idx0 + 1).min(frames - 1);
            let a = (frame_pos - idx0 as f32).clamp(0.0, 1.0);
            (idx0, idx1, a)
        };

        let mut bone_poses = Vec::with_capacity(self.tracks.len());
        for track in &self.tracks {
            let local_translation = track.translations.as_ref().and_then(|ts| {
                if ts.is_empty() {
                    return None;
                }
                let t0 = Vec3::from_array(ts[f0.min(ts.len() - 1)]);
                let t1 = Vec3::from_array(ts[f1.min(ts.len() - 1)]);
                Some(t0.lerp(t1, alpha).to_array())
            });

            let local_rotation = track.rotations.as_ref().and_then(|rs| {
                if rs.is_empty() {
                    return None;
                }
                let r0 = rs[f0.min(rs.len() - 1)];
                let r1 = rs[f1.min(rs.len() - 1)];
                let q0 = Quat::from_xyzw(r0[0], r0[1], r0[2], r0[3]).normalize();
                let mut q1 = Quat::from_xyzw(r1[0], r1[1], r1[2], r1[3]).normalize();
                if q0.dot(q1) < 0.0 {
                    q1 = -q1;
                }
                Some(q0.slerp(q1, alpha).normalize().to_array())
            });

            bone_poses.push(BonePoseOverride {
                bone_id: track.bone_id,
                local_translation,
                local_rotation,
                local_scale: None,
                weight: 1.0,
            });
        }

        let root_motion_delta = self
            .root_motion
            .as_ref()
            .filter(|rm| !rm.is_empty())
            .map(|rm| {
                let s0 = rm[f0.min(rm.len() - 1)];
                let s1 = rm[f1.min(rm.len() - 1)];
                let d0 = Vec3::from_array(s0.delta_m);
                let d1 = Vec3::from_array(s1.delta_m);
                RootMotionSample {
                    delta_m: d0.lerp(d1, alpha).to_array(),
                    delta_yaw_deg: s0.delta_yaw_deg + (s1.delta_yaw_deg - s0.delta_yaw_deg) * alpha,
                }
            });

        SampledClipPose {
            time_sec: wrapped_time,
            normalized_phase,
            bone_poses,
            root_motion_delta,
        }
    }
}

/// In-memory library of loaded `.bclip` animation clips keyed by pack-relative path
/// (e.g. `"clips/entry_initiator.bclip"`).
#[derive(Debug, Clone, Default)]
pub struct BclipLibrary {
    clips: BTreeMap<String, Arc<Bclip>>,
}

impl BclipLibrary {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, key: impl Into<String>, clip: Arc<Bclip>) {
        self.clips.insert(normalize_clip_key(&key.into()), clip);
    }

    pub fn insert_for_pack(&mut self, pack_id: &str, rel_key: &str, clip: Arc<Bclip>) {
        let key = format!("{pack_id}:{}", normalize_clip_key(rel_key));
        self.clips.insert(key, clip);
    }

    pub fn get(&self, key: &str) -> Option<&Arc<Bclip>> {
        self.clips.get(&normalize_clip_key(key))
    }

    pub fn get_for_pack(&self, pack_id: Option<&str>, key: &str) -> Option<&Arc<Bclip>> {
        let norm = normalize_clip_key(key);
        if let Some(pid) = pack_id {
            let scoped = format!("{pid}:{norm}");
            if let Some(c) = self.clips.get(&scoped) {
                return Some(c);
            }
        }
        self.clips.get(&norm)
    }

    pub fn len(&self) -> usize {
        self.clips.len()
    }

    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }

    pub fn clear(&mut self) {
        self.clips.clear();
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.clips.keys().map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Arc<Bclip>)> {
        self.clips.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Load all `.bclip` files under `base_dir.join(clips_dir)`, storing each under its
    /// `base_dir`-relative forward-slash path (e.g. `"clips/entry_initiator.bclip"`).
    pub fn load_dir(&mut self, base_dir: &Path, clips_dir: &str) -> Result<usize, BclipError> {
        self.load_dir_internal(None, base_dir, clips_dir)
    }

    /// Load all `.bclip` files under `base_dir.join(clips_dir)` scoped to `pack_id`
    /// (keyed as `"<pack_id>:<rel_path>"`) so multiple packs never collide.
    pub fn load_dir_for_pack(
        &mut self,
        pack_id: &str,
        base_dir: &Path,
        clips_dir: &str,
    ) -> Result<usize, BclipError> {
        self.load_dir_internal(Some(pack_id), base_dir, clips_dir)
    }

    fn load_dir_internal(
        &mut self,
        pack_id: Option<&str>,
        base_dir: &Path,
        clips_dir: &str,
    ) -> Result<usize, BclipError> {
        let dir = base_dir.join(clips_dir);
        if !dir.exists() || !dir.is_dir() {
            return Ok(0);
        }
        let mut loaded = 0usize;
        let mut stack = vec![dir];
        while let Some(cur) = stack.pop() {
            let mut entries: Vec<_> = std::fs::read_dir(&cur)?.filter_map(Result::ok).collect();
            entries.sort_by_key(|e| e.path());
            for entry in entries {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().and_then(|e| e.to_str()) == Some("bclip") {
                    let clip = Bclip::load_from_file(&path)?;
                    let rel = path
                        .strip_prefix(base_dir)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    match pack_id {
                        Some(pid) => self.insert_for_pack(pid, &rel, Arc::new(clip)),
                        None => self.insert(rel, Arc::new(clip)),
                    }
                    loaded += 1;
                }
            }
        }
        Ok(loaded)
    }

    /// Scan a flat or nested loose `clips/` folder (e.g. `Backlot/clips/` or `<plugin_dir>/clips/`)
    /// inserting clips under `clips/<rel_path>` without overwriting pack-scoped keys.
    pub fn load_loose_clips_dir(&mut self, clips_dir: &Path) -> Result<usize, BclipError> {
        if !clips_dir.exists() || !clips_dir.is_dir() {
            return Ok(0);
        }
        let mut loaded = 0usize;
        let mut stack = vec![clips_dir.to_path_buf()];
        while let Some(cur) = stack.pop() {
            let mut entries: Vec<_> = std::fs::read_dir(&cur)?.filter_map(Result::ok).collect();
            entries.sort_by_key(|e| e.path());
            for entry in entries {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().and_then(|e| e.to_str()) == Some("bclip") {
                    let clip = Bclip::load_from_file(&path)?;
                    let rel = path
                        .strip_prefix(clips_dir)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    self.insert(format!("clips/{rel}"), Arc::new(clip));
                    loaded += 1;
                }
            }
        }
        Ok(loaded)
    }

    /// Resolve a clip by exact key, `"clips/<key>"`, `"<key>.bclip"`, `"clips/<key>.bclip"`,
    /// or filename stem match (case-sensitive deterministic first sorted hit).
    pub fn resolve(&self, key_or_stem: &str) -> Option<(String, &Arc<Bclip>)> {
        let norm = normalize_clip_key(key_or_stem);
        if norm.is_empty() {
            return None;
        }
        let candidates = [
            norm.clone(),
            format!("clips/{norm}"),
            format!("{norm}.bclip"),
            format!("clips/{norm}.bclip"),
        ];
        for c in &candidates {
            if let Some(clip) = self.clips.get(c) {
                return Some((c.clone(), clip));
            }
        }
        for (k, clip) in &self.clips {
            let unprefixed = k.split_once(':').map(|(_, rest)| rest).unwrap_or(k.as_str());
            let file_name = unprefixed.rsplit('/').next().unwrap_or(unprefixed);
            let stem = file_name.strip_suffix(".bclip").unwrap_or(file_name);
            if file_name == norm || stem == norm {
                return Some((k.clone(), clip));
            }
        }
        None
    }
}

fn normalize_clip_key(key: &str) -> String {
    key.trim().replace('\\', "/").trim_start_matches("./").to_string()
}

/// Resolve a `BoneMaskSpec` from `snapshot`, preferring `<pack_id>:<mask_name>` when `mask_name`
/// is unqualified.
pub fn resolve_bone_mask<'a>(
    snapshot: &'a ManifestSnapshot,
    pack_id: Option<&str>,
    mask_name: &str,
) -> Option<&'a BoneMaskSpec> {
    if !mask_name.contains(':') {
        if let Some(pid) = pack_id {
            let scoped = format!("{pid}:{mask_name}");
            if let Some(spec) = snapshot.bone_masks.get(&scoped) {
                return Some(spec);
            }
        }
    }
    snapshot.bone_masks.get(mask_name)
}

/// Filter `poses` according to `BoneMaskSpec` (`bones`, `include_children` via canonical biped
/// hierarchy, and stripping secondary/non-canonical physics bones when `preserve_cloth_hair = true`).
pub fn filter_pose_overrides_by_mask(
    poses: Vec<BonePoseOverride>,
    mask: Option<&BoneMaskSpec>,
) -> Vec<BonePoseOverride> {
    let Some(spec) = mask else {
        return poses;
    };

    let mut allowed_canonical = BTreeSet::new();
    let mut explicit_non_canonical = BTreeSet::new();
    let mut queue = VecDeque::new();

    for name in &spec.bones {
        if let Some(id) = bone_name_to_id(name) {
            if allowed_canonical.insert(id) {
                queue.push_back(id);
            }
        } else if let Ok(raw_id) = name.trim().parse::<u16>() {
            if !is_canonical_biped_bone(raw_id) {
                explicit_non_canonical.insert(raw_id);
            } else if allowed_canonical.insert(raw_id) {
                queue.push_back(raw_id);
            }
        } else if !name.trim().is_empty() {
            explicit_non_canonical.insert(resolve_bone_id(name.trim()));
        }
    }

    if spec.include_children {
        while let Some(id) = queue.pop_front() {
            for &child in canonical_bone_children(id) {
                if allowed_canonical.insert(child) {
                    queue.push_back(child);
                }
            }
        }
    }

    // Only allow implicit non-canonical secondary/physics bones when the mask spans the full
    // body (`SKEL_ROOT` or `SKEL_Pelvis`) with `include_children = true` and
    // `preserve_cloth_hair = false`. Specific limb masks (e.g. `SKEL_R_UpperArm`) must NOT
    // leak unrelated non-canonical facial/cloth/hair bones unless explicitly listed.
    let is_full_body_mask =
        allowed_canonical.contains(&SKEL_ROOT) || allowed_canonical.contains(&SKEL_PELVIS);
    let allow_secondary_children = !spec.preserve_cloth_hair
        && spec.include_children
        && is_full_body_mask;

    poses
        .into_iter()
        .filter(|pose| {
            if !is_canonical_biped_bone(pose.bone_id) {
                if explicit_non_canonical.contains(&pose.bone_id) {
                    return true;
                }
                if spec.preserve_cloth_hair {
                    return false;
                }
                return allow_secondary_children;
            }
            allowed_canonical.contains(&pose.bone_id)
        })
        .collect()
}

pub use backlot_bridge::retarget_tpose_overrides_to_default_biped;

/// $C^2$-continuous quintic smootherstep on `[0.0, 1.0]` (`6t^5 - 15t^4 + 10t^3`)
/// with zero velocity AND zero acceleration discontinuities at both endpoints (`t = 0` and `t = 1`).
#[inline]
pub fn smootherstep01(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let t = x.clamp(0.0, 1.0);
    t * t * t * (t * (6.0 * t - 15.0) + 10.0)
}

/// Compute $C^2$-smooth `blend_in_sec` / `blend_out_sec` weight ramp in `[0.0, 1.0]`.
pub fn compute_clip_blend_weight(
    elapsed_in_node: f32,
    elapsed_in_cycle: f32,
    duration_sec: Option<f32>,
    blend_in_sec: f32,
    blend_out_sec: f32,
    looping: bool,
) -> f32 {
    let mut in_dur = if blend_in_sec.is_finite() {
        blend_in_sec.max(0.0)
    } else {
        0.0
    };
    let mut out_dur = if !looping && blend_out_sec.is_finite() {
        blend_out_sec.max(0.0)
    } else {
        0.0
    };
    if let Some(dur) = duration_sec {
        if dur.is_finite() && dur > 0.0 && in_dur + out_dur > dur {
            let scale = dur / (in_dur + out_dur);
            in_dur *= scale;
            out_dur *= scale;
        }
    }

    let w_in = if in_dur > 1e-4 {
        smootherstep01(elapsed_in_node.max(0.0) / in_dur)
    } else {
        1.0
    };
    let w_out = match duration_sec {
        Some(dur) if dur.is_finite() && dur > 0.0 && out_dur > 1e-4 && !looping => {
            smootherstep01((dur - elapsed_in_cycle).max(0.0) / out_dur)
        }
        _ => 1.0,
    };
    (w_in * w_out).clamp(0.0, 1.0)
}

fn quantize_half_mm(meters: f32) -> i16 {
    let v = (meters * 2000.0).round();
    if v.is_finite() {
        v.clamp(-32767.0, 32767.0) as i16
    } else {
        0
    }
}

fn quantize_quat_i16(component: f32) -> i16 {
    let v = (component * 32767.0).round();
    if v.is_finite() {
        v.clamp(-32767.0, 32767.0) as i16
    } else {
        0
    }
}

fn quantize_centideg(deg: f32) -> i16 {
    let v = (deg * 100.0).round();
    if v.is_finite() {
        v.clamp(-32767.0, 32767.0) as i16
    } else {
        0
    }
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, BclipError> {
    let slice: [u8; 2] = bytes
        .get(offset..offset + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or(BclipError::Truncated("u16"))?;
    Ok(u16::from_le_bytes(slice))
}

fn read_i16_le(bytes: &[u8], offset: usize) -> Result<i16, BclipError> {
    let slice: [u8; 2] = bytes
        .get(offset..offset + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or(BclipError::Truncated("i16"))?;
    Ok(i16::from_le_bytes(slice))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, BclipError> {
    let slice: [u8; 4] = bytes
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or(BclipError::Truncated("u32"))?;
    Ok(u32::from_le_bytes(slice))
}

fn read_u64_le(bytes: &[u8], offset: usize) -> Result<u64, BclipError> {
    let slice: [u8; 8] = bytes
        .get(offset..offset + 8)
        .and_then(|s| s.try_into().ok())
        .ok_or(BclipError::Truncated("u64"))?;
    Ok(u64::from_le_bytes(slice))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_clip(looping: bool) -> Bclip {
        let q0 = Quat::IDENTITY;
        let q1 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let flags = if looping {
            BclipFlags::LOOPING | BclipFlags::HAS_ROOT_MOTION
        } else {
            BclipFlags::HAS_ROOT_MOTION
        };
        Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags,
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 1,
                reserved: 0,
                duration_ms: 1000,
                clip_id_hash: fnv1a_64(b"test_clip"),
            },
            tracks: vec![BclipTrack {
                bone_id: 57005, // SKEL_R_Hand
                translations: Some(vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]]),
                rotations: Some(vec![q0.to_array(), q1.to_array()]),
            }],
            root_motion: Some(vec![
                RootMotionSample {
                    delta_m: [0.0, 0.0, 0.0],
                    delta_yaw_deg: 0.0,
                },
                RootMotionSample {
                    delta_m: [0.0, 0.5, 0.0],
                    delta_yaw_deg: 15.0,
                },
            ]),
            markers: vec![BclipMarker {
                time_ms: 500,
                kind: BclipMarkerKind::PropAttach,
                name: "prop_cup".to_string(),
            }],
        }
    }

    #[test]
    fn bclip_roundtrip_and_checksum_verification() {
        let clip = sample_clip(false);
        let bytes = clip.to_bytes();
        let decoded = Bclip::from_bytes(&bytes).expect("valid bclip must decode");
        assert_eq!(decoded.header, clip.header);
        assert_eq!(decoded.tracks.len(), 1);
        assert_eq!(decoded.markers, clip.markers);
        assert_eq!(decoded.root_motion.as_ref().unwrap().len(), 2);

        // Corrupt a byte in payload -> checksum mismatch
        let mut corrupted = bytes.clone();
        corrupted[10] ^= 0xFF;
        assert!(matches!(
            Bclip::from_bytes(&corrupted),
            Err(BclipError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn bclip_rejects_bad_magic_truncated_and_oversized() {
        let mut bytes = sample_clip(false).to_bytes();
        bytes[0..4].copy_from_slice(b"NOPE");
        // Re-sign checksum so magic check runs
        let payload_end = bytes.len() - 8;
        let csum = fnv1a_64(&bytes[..payload_end]);
        bytes[payload_end..].copy_from_slice(&csum.to_le_bytes());
        assert!(matches!(
            Bclip::from_bytes(&bytes),
            Err(BclipError::InvalidMagic(_))
        ));

        // Truncated
        assert!(matches!(
            Bclip::from_bytes(&bytes[..12]),
            Err(BclipError::TooShort { .. })
        ));

        // Oversized
        let oversized = vec![0u8; MAX_BCLIP_BYTES + 1];
        assert!(matches!(
            Bclip::from_bytes(&oversized),
            Err(BclipError::Oversized { .. })
        ));
    }

    #[test]
    fn bclip_slerp_midpoint_and_looping_wrap() {
        // 3 frames at 2 fps => frame 0 at 0.0s, frame 1 at 0.5s, frame 2 at 1.0s
        let q0 = Quat::IDENTITY;
        let q1 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let q2 = Quat::from_rotation_z(std::f32::consts::PI);
        let clip = Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::LOOPING,
                fps: 2,
                bone_count: 1,
                frame_count: 3,
                marker_count: 0,
                reserved: 0,
                duration_ms: 1000,
                clip_id_hash: fnv1a_64(b"slerp_loop"),
            },
            tracks: vec![BclipTrack {
                bone_id: 57005,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [1.0, 0.0, 0.0]]),
                rotations: Some(vec![q0.to_array(), q1.to_array(), q2.to_array()]),
            }],
            root_motion: None,
            markers: vec![],
        };

        // Sample at 0.25s => midpoint between frame 0 and frame 1 (45 deg Z)
        let mid = clip.sample(0.25);
        assert_eq!(mid.bone_poses.len(), 1);
        let tx = mid.bone_poses[0].local_translation.unwrap()[0];
        assert!((tx - 0.25).abs() < 1e-3, "expected tx ~0.25, got {tx}");
        let rot = Quat::from_array(mid.bone_poses[0].local_rotation.unwrap());
        let expected_mid = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        assert!(
            rot.angle_between(expected_mid) < 1e-3,
            "expected ~45deg slerp midpoint, angle diff = {}",
            rot.angle_between(expected_mid)
        );

        // Looping wrap: 1.25s wraps to 0.25s
        let wrapped = clip.sample(1.25);
        assert!((wrapped.time_sec - 0.25).abs() < 1e-5);
        let wrapped_tx = wrapped.bone_poses[0].local_translation.unwrap()[0];
        assert!((wrapped_tx - 0.25).abs() < 1e-3);

        // Looping wrap-around interpolation across frame (N-1) -> frame 0 when duration spans N / fps.
        let q_end = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let full_cycle = Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::LOOPING,
                fps: 2,
                bone_count: 1,
                frame_count: 3,
                marker_count: 0,
                reserved: 0,
                duration_ms: 1500, // 3 frames / 2 fps = 1.5s
                clip_id_hash: fnv1a_64(b"slerp_loop_wrap_segment"),
            },
            tracks: vec![BclipTrack {
                bone_id: 57005,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [1.0, 0.0, 0.0]]),
                rotations: Some(vec![q0.to_array(), q1.to_array(), q_end.to_array()]),
            }],
            root_motion: None,
            markers: vec![],
        };
        // At 1.25s (frame_pos = 2.5): halfway from frame 2 (1.0, 90deg) back to frame 0 (0.0, 0deg).
        let wrap_mid = full_cycle.sample(1.25);
        let wrap_tx = wrap_mid.bone_poses[0].local_translation.unwrap()[0];
        assert!(
            (wrap_tx - 0.5).abs() < 1e-3,
            "expected wrap midpoint tx ~0.5, got {wrap_tx}"
        );
        let wrap_rot = Quat::from_array(wrap_mid.bone_poses[0].local_rotation.unwrap());
        let expected_quarter_pi = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        assert!(
            wrap_rot.angle_between(expected_quarter_pi) < 1e-3,
            "expected wrap midpoint slerp (~45 deg), diff = {}",
            wrap_rot.angle_between(expected_quarter_pi)
        );
    }

    #[test]
    fn bclip_library_loads_directory() {
        let dir = std::env::temp_dir().join(format!("backlot_bclip_lib_test_{}", std::process::id()));
        let clips_dir = dir.join("clips");
        std::fs::create_dir_all(&clips_dir).unwrap();
        let clip_path = clips_dir.join("entry_initiator.bclip");
        std::fs::write(&clip_path, sample_clip(false).to_bytes()).unwrap();

        let mut lib = BclipLibrary::new();
        let count = lib.load_dir(&dir, "clips").unwrap();
        assert_eq!(count, 1);
        assert!(lib.get("clips/entry_initiator.bclip").is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn limb_mask_does_not_leak_unrelated_non_canonical_bones() {
        use crate::manifest::BoneMaskMode;
        use backlot_bridge::bones::{SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_UPPER_ARM};

        let limb_mask = BoneMaskSpec {
            mode: BoneMaskMode::Override,
            bones: vec!["SKEL_R_UpperArm".into()],
            include_children: true,
            preserve_cloth_hair: false,
        };
        let jaw_id = resolve_bone_id("FACIAL_jaw");
        let cloth_id = 9999u16;
        let poses = vec![
            BonePoseOverride {
                bone_id: SKEL_R_UPPER_ARM,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: SKEL_R_FOREARM,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: SKEL_R_HAND,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: jaw_id,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: cloth_id,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            },
        ];

        let filtered = filter_pose_overrides_by_mask(poses.clone(), Some(&limb_mask));
        let ids: Vec<u16> = filtered.iter().map(|p| p.bone_id).collect();
        assert_eq!(ids, vec![SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND]);

        // Explicitly listing a non-canonical bone in a limb mask still permits it.
        let explicit_mask = BoneMaskSpec {
            bones: vec!["SKEL_R_UpperArm".into(), "FACIAL_jaw".into()],
            ..limb_mask
        };
        let filtered_explicit = filter_pose_overrides_by_mask(poses, Some(&explicit_mask));
        let explicit_ids: Vec<u16> = filtered_explicit.iter().map(|p| p.bone_id).collect();
        assert!(explicit_ids.contains(&jaw_id));
        assert!(!explicit_ids.contains(&cloth_id));
    }

    #[test]
    fn sample_with_looping_duration_ms_consistency_and_to_bytes_validation() {
        // 11 frames at 30fps -> nominal (frames - 1)/fps = 10/30 = 333.33ms, stored as 333ms.
        let frames = 11usize;
        let translations: Vec<[f32; 3]> = (0..frames).map(|i| [i as f32 * 0.1, 0.0, 0.0]).collect();
        let clip = Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: frames as u32,
                marker_count: 0,
                reserved: 0,
                duration_ms: 333,
                clip_id_hash: fnv1a_64(b"dur_rounding"),
            },
            tracks: vec![BclipTrack {
                bone_id: 57005,
                translations: Some(translations),
                rotations: None,
            }],
            root_motion: None,
            markers: Vec::new(),
        };
        // At exact duration_ms = 0.333s, non-looping clip must reach final frame (x = 1.0).
        let end_pose = clip.sample_with_looping(0.333, false);
        let end_x = end_pose.bone_poses[0].local_translation.unwrap()[0];
        assert!((end_x - 1.0).abs() < 1e-4, "expected final frame x=1.0, got {end_x}");

        // to_bytes / try_to_bytes rejects mismatched track or root_motion lengths.
        let mut bad_track = sample_clip(false);
        bad_track.tracks[0].translations = Some(vec![[0.0; 3]; 1]); // header says 2 frames
        assert!(matches!(bad_track.try_to_bytes(), Err(BclipError::InvalidHeader(_))));
        assert!(std::panic::catch_unwind(|| bad_track.to_bytes()).is_err());

        let mut bad_rm = sample_clip(false);
        bad_rm.root_motion = Some(vec![RootMotionSample {
            delta_m: [0.0; 3],
            delta_yaw_deg: 0.0,
        }]); // header says 2 frames
        assert!(matches!(bad_rm.try_to_bytes(), Err(BclipError::InvalidHeader(_))));
        assert!(std::panic::catch_unwind(|| bad_rm.to_bytes()).is_err());
    }

    #[test]
    fn tpose_retargeting_to_default_biped_preserves_exact_canonical_arm_and_socket_pose() {
        use backlot_bridge::{
            bones::{
                default_biped_local_bones, SKEL_L_FOREARM, SKEL_L_HAND, SKEL_L_UPPER_ARM,
                SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_UPPER_ARM,
            },
            solve_fk_world_bones, SkeletonMetrics, TransformPod,
        };

        let skel = SkeletonMetrics::preset_average();
        let local_rest = default_biped_local_bones(skel);
        let len_of = |id: u16| -> f32 {
            local_rest
                .iter()
                .find_map(|&(b, tf)| (b == id).then(|| tf.position_vec3().length()))
                .unwrap()
        };
        let l1 = len_of(SKEL_L_FOREARM);
        let l2 = len_of(SKEL_L_HAND);

        // In Canonical T-Pose (`L arm = +X`, `R arm = -X`):
        // - `L_UpperArm = R_y(+90 deg)` swings `+X` straight down `-Z`.
        // - `L_Forearm = R_z(-90 deg)` swings `+X` forward `-Y` (so after upper arm R_y(+90), elbow bends forward `-Y`).
        // - `L_Hand = IDENTITY` keeps canonical orientation `R_y(+90) * R_z(-90)`.
        let q_l_ua = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let q_l_fa = Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2);
        let q_r_ua = Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2);
        let q_r_fa = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let mk = |bone_id: u16, q: Quat| BonePoseOverride {
            bone_id,
            local_translation: None,
            local_rotation: Some(q.to_array()),
            local_scale: None,
            weight: 1.0,
        };
        let mut overrides = vec![
            mk(SKEL_L_UPPER_ARM, q_l_ua),
            mk(SKEL_L_FOREARM, q_l_fa),
            mk(SKEL_L_HAND, Quat::IDENTITY),
            mk(SKEL_R_UPPER_ARM, q_r_ua),
            mk(SKEL_R_FOREARM, q_r_fa),
            mk(SKEL_R_HAND, Quat::IDENTITY),
        ];
        retarget_tpose_overrides_to_default_biped(skel, &mut overrides);
        let bones = solve_fk_world_bones(TransformPod::IDENTITY, skel, &overrides);
        let pos_rot = |id: u16| -> (Vec3, Quat) {
            bones
                .iter()
                .find_map(|&(b, tf)| (b == id).then(|| (tf.position_vec3(), tf.rotation_quat())))
                .unwrap()
        };

        let (p_lsh, _) = pos_rot(SKEL_L_UPPER_ARM);
        let (p_lel, _) = pos_rot(SKEL_L_FOREARM);
        let (p_lwr, r_lwr) = pos_rot(SKEL_L_HAND);
        let expected_lel = p_lsh + Vec3::new(0.0, 0.0, -l1);
        let expected_lwr = expected_lel + Vec3::new(0.0, -l2, 0.0);
        assert!((p_lel - expected_lel).length() < 1e-4, "left elbow mismatch: {p_lel:?} vs {expected_lel:?}");
        assert!((p_lwr - expected_lwr).length() < 1e-4, "left wrist mismatch: {p_lwr:?} vs {expected_lwr:?}");
        let expected_r_lwr = (q_l_ua * q_l_fa).normalize();
        assert!(
            r_lwr.angle_between(expected_r_lwr) < 1e-4,
            "left hand canonical orientation mismatch: {:.4} rad",
            r_lwr.angle_between(expected_r_lwr)
        );

        let (p_rsh, _) = pos_rot(SKEL_R_UPPER_ARM);
        let (p_rel, _) = pos_rot(SKEL_R_FOREARM);
        let (p_rwr, r_rwr) = pos_rot(SKEL_R_HAND);
        let expected_rel = p_rsh + Vec3::new(0.0, 0.0, -l1);
        let expected_rwr = expected_rel + Vec3::new(0.0, -l2, 0.0);
        assert!((p_rel - expected_rel).length() < 1e-4, "right elbow mismatch: {p_rel:?} vs {expected_rel:?}");
        assert!((p_rwr - expected_rwr).length() < 1e-4, "right wrist mismatch: {p_rwr:?} vs {expected_rwr:?}");
        let expected_r_rwr = (q_r_ua * q_r_fa).normalize();
        assert!(
            r_rwr.angle_between(expected_r_rwr) < 1e-4,
            "right hand canonical orientation mismatch: {:.4} rad",
            r_rwr.angle_between(expected_r_rwr)
        );
    }
}
