use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use backlot_bridge::TransformPod;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const BSDF_MAGIC: [u8; 4] = *b"BSDF";
pub const BSDF_VERSION: u16 = 1;
pub const BSDF_HEADER_BYTES: usize = 32;
pub const BSDF_TRAILER_BYTES: usize = 8;
pub const BSDF_MIN_DIM: u8 = 4;
pub const BSDF_MAX_DIM: u8 = 32;
pub const BSDF_DEFAULT_DIM: u8 = 16;
pub const BSDF_DEFAULT_VOXEL_SIZE_MM: f32 = 1.0;
pub const BSDF_MIN_VOXEL_SIZE_MM: f32 = 0.25;
pub const BSDF_MAX_VOXEL_SIZE_MM: f32 = 50.0;

const FNV1A_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
const FNV1A_PRIME: u64 = 0x00000100000001b3;

fn fnv1a_64(data: &[u8]) -> u64 {
    let mut h = FNV1A_OFFSET_BASIS;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(FNV1A_PRIME);
    }
    h
}

/// Errors produced when loading, validating, or baking `.bsdf` local SDF grids.
#[derive(Debug, Error)]
pub enum LocalSdfError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("buffer too short for .bsdf header and trailer")]
    TooShort,
    #[error("invalid .bsdf magic bytes")]
    BadMagic,
    #[error("unsupported .bsdf version")]
    UnsupportedVersion,
    #[error("invalid .bsdf grid dimensions (each axis must be in 4..=32)")]
    InvalidDimensions,
    #[error("invalid .bsdf voxel size (must be finite and in 0.25..=50.0 mm)")]
    InvalidVoxelSize,
    #[error("non-finite .bsdf origin_local")]
    NonFiniteOrigin,
    #[error("byte length does not match .bsdf header dimensions")]
    SizeMismatch,
    #[error(".bsdf FNV-1a-64 checksum mismatch")]
    ChecksumMismatch,
}

/// Binary `.bsdf` v1 header metadata.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LocalSdfHeader {
    pub version: u16,
    pub flags: u16,
    pub dims: [u8; 3],
    pub parent_bone_id: u16,
    pub voxel_size_mm: f32,
    pub origin_local: [f32; 3],
}

impl Default for LocalSdfHeader {
    fn default() -> Self {
        Self {
            version: BSDF_VERSION,
            flags: 0,
            dims: [BSDF_DEFAULT_DIM, BSDF_DEFAULT_DIM, BSDF_DEFAULT_DIM],
            parent_bone_id: 0,
            voxel_size_mm: BSDF_DEFAULT_VOXEL_SIZE_MM,
            origin_local: [0.0, 0.0, 0.0],
        }
    }
}

/// Result of sampling a [`LocalSdfGrid`] in parent-bone local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalSdfSample {
    pub signed_distance_m: f32,
    pub normal_local: Vec3,
}

/// Centerline station extracted directly from a `.bsdf` cavity grid via SDF ridge tracking.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsdfCorridorSample {
    pub depth_m: f32,
    pub center_local: Vec3,
    pub lumen_radius_m: f32,
}

/// Quantized 3D signed-distance grid in parent-bone local space (`.bsdf` v1).
#[derive(Debug, Clone, PartialEq)]
pub struct LocalSdfGrid {
    pub header: LocalSdfHeader,
    pub voxels: Vec<i8>,
}

impl LocalSdfGrid {
    /// Decode and validate a `.bsdf` v1 binary buffer.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, LocalSdfError> {
        if bytes.len() < BSDF_HEADER_BYTES + BSDF_TRAILER_BYTES {
            return Err(LocalSdfError::TooShort);
        }
        if bytes[0..4] != BSDF_MAGIC {
            return Err(LocalSdfError::BadMagic);
        }

        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != BSDF_VERSION {
            return Err(LocalSdfError::UnsupportedVersion);
        }

        let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
        let dims = [bytes[8], bytes[9], bytes[10]];
        if !dims_valid(dims) {
            return Err(LocalSdfError::InvalidDimensions);
        }

        let parent_bone_id = u16::from_le_bytes([bytes[12], bytes[13]]);
        let voxel_size_mm = f32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        if !voxel_size_valid(voxel_size_mm) {
            return Err(LocalSdfError::InvalidVoxelSize);
        }

        let origin_local = [
            f32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
            f32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
            f32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]),
        ];
        if !origin_valid(origin_local) {
            return Err(LocalSdfError::NonFiniteOrigin);
        }

        let payload_len = (dims[0] as usize) * (dims[1] as usize) * (dims[2] as usize);
        let payload_end = BSDF_HEADER_BYTES + payload_len;
        let expected_total = payload_end + BSDF_TRAILER_BYTES;
        if bytes.len() != expected_total {
            return Err(LocalSdfError::SizeMismatch);
        }

        let expected_checksum = fnv1a_64(&bytes[..payload_end]);
        let stored_checksum = u64::from_le_bytes([
            bytes[payload_end],
            bytes[payload_end + 1],
            bytes[payload_end + 2],
            bytes[payload_end + 3],
            bytes[payload_end + 4],
            bytes[payload_end + 5],
            bytes[payload_end + 6],
            bytes[payload_end + 7],
        ]);
        if expected_checksum != stored_checksum {
            return Err(LocalSdfError::ChecksumMismatch);
        }

        let voxels = bytes[BSDF_HEADER_BYTES..payload_end]
            .iter()
            .map(|&b| b as i8)
            .collect();

        Ok(Self {
            header: LocalSdfHeader {
                version,
                flags,
                dims,
                parent_bone_id,
                voxel_size_mm,
                origin_local,
            },
            voxels,
        })
    }

    /// Validate and encode this grid into a `.bsdf` v1 binary buffer with FNV-1a-64 trailer.
    pub fn try_to_bytes(&self) -> Result<Vec<u8>, LocalSdfError> {
        if !dims_valid(self.header.dims) {
            return Err(LocalSdfError::InvalidDimensions);
        }
        if !voxel_size_valid(self.header.voxel_size_mm) {
            return Err(LocalSdfError::InvalidVoxelSize);
        }
        if !origin_valid(self.header.origin_local) {
            return Err(LocalSdfError::NonFiniteOrigin);
        }
        let expected_voxels = (self.header.dims[0] as usize)
            * (self.header.dims[1] as usize)
            * (self.header.dims[2] as usize);
        if self.voxels.len() != expected_voxels {
            return Err(LocalSdfError::SizeMismatch);
        }

        let mut buf = Vec::with_capacity(
            BSDF_HEADER_BYTES + self.voxels.len() + BSDF_TRAILER_BYTES,
        );
        buf.extend_from_slice(&BSDF_MAGIC);
        buf.extend_from_slice(&self.header.version.to_le_bytes());
        buf.extend_from_slice(&self.header.flags.to_le_bytes());
        buf.extend_from_slice(&self.header.dims);
        buf.push(0u8); // reserved
        buf.extend_from_slice(&self.header.parent_bone_id.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes()); // reserved2
        buf.extend_from_slice(&self.header.voxel_size_mm.to_le_bytes());
        for coord in self.header.origin_local {
            buf.extend_from_slice(&coord.to_le_bytes());
        }
        for &v in &self.voxels {
            buf.push(v.clamp(-127, 127) as u8);
        }
        let checksum = fnv1a_64(&buf);
        buf.extend_from_slice(&checksum.to_le_bytes());
        Ok(buf)
    }

    /// Encode this grid into a `.bsdf` v1 binary buffer with FNV-1a-64 trailer.
    ///
    /// Panics if `self.voxels.len() != dx * dy * dz` or header metadata is invalid;
    /// use [`Self::try_to_bytes`] for fallible encoding.
    pub fn to_bytes(&self) -> Vec<u8> {
        let expected_voxels = (self.header.dims[0] as usize)
            * (self.header.dims[1] as usize)
            * (self.header.dims[2] as usize);
        assert_eq!(
            self.voxels.len(),
            expected_voxels,
            "LocalSdfGrid::to_bytes: voxels.len() ({}) != dims {:?} product ({})",
            self.voxels.len(),
            self.header.dims,
            expected_voxels
        );
        self.try_to_bytes()
            .expect("LocalSdfGrid::to_bytes: invalid header metadata")
    }

    /// Load and validate a `.bsdf` v1 file from disk.
    pub fn load_from_file(path: &Path) -> Result<Self, LocalSdfError> {
        let bytes = std::fs::read(path)?;
        Self::from_bytes(&bytes)
    }

    /// Bake a quantized `.bsdf` v1 grid by evaluating `sdf_fn(pos_local_m)` at each voxel center.
    pub fn bake_from_fn<F: Fn(Vec3) -> f32>(
        dims: [u8; 3],
        voxel_size_mm: f32,
        origin_local: [f32; 3],
        parent_bone_id: u16,
        sdf_fn: F,
    ) -> Result<Self, LocalSdfError> {
        if !dims_valid(dims) {
            return Err(LocalSdfError::InvalidDimensions);
        }
        if !voxel_size_valid(voxel_size_mm) {
            return Err(LocalSdfError::InvalidVoxelSize);
        }
        if !origin_valid(origin_local) {
            return Err(LocalSdfError::NonFiniteOrigin);
        }

        let dx = dims[0] as usize;
        let dy = dims[1] as usize;
        let dz = dims[2] as usize;
        let voxel_m = voxel_size_mm * 0.001;
        let origin = Vec3::from_array(origin_local);

        let mut voxels = Vec::with_capacity(dx * dy * dz);
        for z in 0..dz {
            for y in 0..dy {
                for x in 0..dx {
                    let pos = origin + Vec3::new(x as f32, y as f32, z as f32) * voxel_m;
                    let dist_m = sdf_fn(pos);
                    let q = if dist_m.is_nan() {
                        0
                    } else if dist_m.is_infinite() {
                        if dist_m.is_sign_positive() {
                            127
                        } else {
                            -127
                        }
                    } else {
                        (dist_m / voxel_m).round().clamp(-127.0, 127.0) as i8
                    };
                    voxels.push(q);
                }
            }
        }

        Ok(Self {
            header: LocalSdfHeader {
                version: BSDF_VERSION,
                flags: 0,
                dims,
                parent_bone_id,
                voxel_size_mm,
                origin_local,
            },
            voxels,
        })
    }

    /// Sample signed distance (meters) and smooth unit normal in parent-bone local space.
    ///
    /// Returns `None` if `pos_local` is non-finite, outside `[origin, origin + (dims - 1) * voxel_m]`,
    /// or if the grid metadata/payload is malformed.
    pub fn sample_local(&self, pos_local: Vec3) -> Option<LocalSdfSample> {
        if !pos_local.is_finite() {
            return None;
        }
        if !dims_valid(self.header.dims)
            || !voxel_size_valid(self.header.voxel_size_mm)
            || !origin_valid(self.header.origin_local)
        {
            return None;
        }

        let dx = self.header.dims[0] as usize;
        let dy = self.header.dims[1] as usize;
        let dz = self.header.dims[2] as usize;
        if self.voxels.len() != dx * dy * dz {
            return None;
        }

        let voxel_m = self.header.voxel_size_mm * 0.001;
        let origin = Vec3::from_array(self.header.origin_local);
        let max_idx = Vec3::new((dx - 1) as f32, (dy - 1) as f32, (dz - 1) as f32);
        let max_corner = origin + max_idx * voxel_m;

        if pos_local.x < origin.x
            || pos_local.x > max_corner.x
            || pos_local.y < origin.y
            || pos_local.y > max_corner.y
            || pos_local.z < origin.z
            || pos_local.z > max_corner.z
        {
            return None;
        }

        let g = ((pos_local - origin) / voxel_m).clamp(Vec3::ZERO, max_idx);
        let signed_distance_m = self.trilinear_m(g, dx, dy, dz, voxel_m);

        // Central finite difference in grid space (2.0 voxel step), clamped to grid bounds
        // so boundary samples degrade cleanly to one-sided differences and quantization
        // noise from i8 rounding is smoothed across neighboring cells.
        let h = 2.0_f32;
        let gx_p = (g.x + h).min(max_idx.x);
        let gx_m = (g.x - h).max(0.0);
        let gy_p = (g.y + h).min(max_idx.y);
        let gy_m = (g.y - h).max(0.0);
        let gz_p = (g.z + h).min(max_idx.z);
        let gz_m = (g.z - h).max(0.0);

        let grad_x = if gx_p - gx_m > 1e-6 {
            (self.trilinear_m(Vec3::new(gx_p, g.y, g.z), dx, dy, dz, voxel_m)
                - self.trilinear_m(Vec3::new(gx_m, g.y, g.z), dx, dy, dz, voxel_m))
                / ((gx_p - gx_m) * voxel_m)
        } else {
            0.0
        };
        let grad_y = if gy_p - gy_m > 1e-6 {
            (self.trilinear_m(Vec3::new(g.x, gy_p, g.z), dx, dy, dz, voxel_m)
                - self.trilinear_m(Vec3::new(g.x, gy_m, g.z), dx, dy, dz, voxel_m))
                / ((gy_p - gy_m) * voxel_m)
        } else {
            0.0
        };
        let grad_z = if gz_p - gz_m > 1e-6 {
            (self.trilinear_m(Vec3::new(g.x, g.y, gz_p), dx, dy, dz, voxel_m)
                - self.trilinear_m(Vec3::new(g.x, g.y, gz_m), dx, dy, dz, voxel_m))
                / ((gz_p - gz_m) * voxel_m)
        } else {
            0.0
        };

        let grad = Vec3::new(grad_x, grad_y, grad_z);
        let normal_local = if grad.is_finite() && grad.length_squared() > 1e-12 {
            grad.normalize()
        } else {
            Vec3::Z
        };

        Some(LocalSdfSample {
            signed_distance_m,
            normal_local,
        })
    }

    /// Sample signed distance (meters) and smooth unit normal in world space given `bone_world`.
    pub fn sample_world(&self, bone_world: TransformPod, pos_world: Vec3) -> Option<(f32, Vec3)> {
        self.sample_world_scaled(bone_world, 1.0, pos_world)
    }

    /// Sample signed distance (meters) and smooth unit normal in world space given `bone_world`
    /// and uniform `parent_scale`, dividing the local query by `s` and scaling the returned
    /// signed distance by `s`.
    pub fn sample_world_scaled(
        &self,
        bone_world: TransformPod,
        parent_scale: f32,
        pos_world: Vec3,
    ) -> Option<(f32, Vec3)> {
        if !pos_world.is_finite() || !parent_scale.is_finite() || parent_scale <= 1e-6 {
            return None;
        }
        let s = parent_scale;
        let bone_pos = bone_world.position_vec3();
        if !bone_pos.is_finite() {
            return None;
        }
        let bone_rot = bone_world.rotation_quat();
        let pos_local = (bone_rot.inverse() * (pos_world - bone_pos)) / s;
        let sample = self.sample_local(pos_local)?;
        let dist_world = sample.signed_distance_m * s;
        if !dist_world.is_finite() {
            return None;
        }
        let rotated = bone_rot * sample.normal_local;
        let normal_world = if rotated.is_finite() && rotated.length_squared() > 1e-12 {
            rotated.normalize()
        } else {
            Vec3::Z
        };
        Some((dist_world, normal_world))
    }

    /// Extract centerline stations & positive lumen radii directly from a cavity `.bsdf` grid
    /// (convention: positive inside open lumen, zero on cavity wall, negative in solid tissue).
    ///
    /// Starting at `entry_local` and marching along unit `inward_local` up to `max_depth_m`,
    /// performs damped perpendicular gradient-ascent centering at each station so curved canals
    /// automatically derive accurate centerline waypoints and cross-section radii without manual
    /// `[[depth_waypoints]]` boilerplate in scene manifests.
    pub fn extract_corridor_profile(
        &self,
        entry_local: Vec3,
        inward_local: Vec3,
        max_depth_m: f32,
        steps: usize,
    ) -> Vec<BsdfCorridorSample> {
        if !entry_local.is_finite()
            || !inward_local.is_finite()
            || !max_depth_m.is_finite()
            || max_depth_m <= 1e-4
        {
            return Vec::new();
        }
        let Some(axis) = inward_local.try_normalize() else {
            return Vec::new();
        };
        let n = steps.clamp(3, 16);
        let voxel_m = (self.header.voxel_size_mm * 0.001).clamp(0.0005, 0.05);
        let mut out = Vec::with_capacity(n);
        let mut cur_center = entry_local;
        let step_len = max_depth_m / ((n - 1) as f32);

        for i in 0..n {
            let depth_m = (i as f32) * step_len;
            if i > 0 {
                cur_center += axis * step_len;
            }
            // Refine transverse center onto the local positive SDF ridge (up to 4 micro-steps).
            let mut best_p = cur_center;
            let Some(mut best_s) = self.sample_local(best_p) else {
                if out.is_empty() {
                    continue;
                }
                break;
            };
            if i > 0 && best_s.signed_distance_m <= 0.0015 {
                // Reached closed terminal tissue wall of the `.bsdf` cavity.
                break;
            }
            for _ in 0..4 {
                let g_perp = best_s.normal_local - axis * best_s.normal_local.dot(axis);
                let Some(g_dir) = g_perp.try_normalize() else {
                    break;
                };
                let cand_p = best_p + g_dir * (0.45 * voxel_m);
                let Some(cand_s) = self.sample_local(cand_p) else {
                    break;
                };
                if cand_s.signed_distance_m > best_s.signed_distance_m + 1e-5 {
                    best_p = cand_p;
                    best_s = cand_s;
                } else {
                    break;
                }
            }
            cur_center = best_p;
            // At the `s = 0` entry aperture plane, trilinear interpolation can blend across the
            // exterior-air boundary (`s < 0`). Sample 1 voxel inward along `axis` to recover the
            // true interior aperture radius without biasing the entry position.
            let mut sampled_r = best_s.signed_distance_m;
            if i == 0 && sampled_r < voxel_m {
                if let Some(inward_s) = self.sample_local(best_p + axis * voxel_m) {
                    if inward_s.signed_distance_m > sampled_r {
                        sampled_r = inward_s.signed_distance_m;
                    }
                }
            }
            let lumen_r = sampled_r.clamp(0.004, 0.12);
            out.push(BsdfCorridorSample {
                depth_m,
                center_local: best_p,
                lumen_radius_m: lumen_r,
            });
        }
        out
    }

    #[inline]
    fn trilinear_m(&self, g: Vec3, dx: usize, dy: usize, dz: usize, voxel_m: f32) -> f32 {
        let ix = (g.x.floor() as usize).min(dx - 2);
        let iy = (g.y.floor() as usize).min(dy - 2);
        let iz = (g.z.floor() as usize).min(dz - 2);

        let fx = (g.x - ix as f32).clamp(0.0, 1.0);
        let fy = (g.y - iy as f32).clamp(0.0, 1.0);
        let fz = (g.z - iz as f32).clamp(0.0, 1.0);

        let idx = |x: usize, y: usize, z: usize| -> f32 {
            self.voxels[(z * dy + y) * dx + x] as f32
        };

        let c000 = idx(ix, iy, iz);
        let c100 = idx(ix + 1, iy, iz);
        let c010 = idx(ix, iy + 1, iz);
        let c110 = idx(ix + 1, iy + 1, iz);
        let c001 = idx(ix, iy, iz + 1);
        let c101 = idx(ix + 1, iy, iz + 1);
        let c011 = idx(ix, iy + 1, iz + 1);
        let c111 = idx(ix + 1, iy + 1, iz + 1);

        let c00 = c000 + (c100 - c000) * fx;
        let c10 = c010 + (c110 - c010) * fx;
        let c01 = c001 + (c101 - c001) * fx;
        let c11 = c011 + (c111 - c011) * fx;

        let c0 = c00 + (c10 - c00) * fy;
        let c1 = c01 + (c11 - c01) * fy;

        (c0 + (c1 - c0) * fz) * voxel_m
    }
}

/// Deterministic library of `.bsdf` grids keyed by relative path or `<pack_id>:<rel_path>`.
#[derive(Debug, Clone, Default)]
pub struct LocalSdfLibrary {
    grids: BTreeMap<String, Arc<LocalSdfGrid>>,
}

impl LocalSdfLibrary {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, key: impl Into<String>, grid: Arc<LocalSdfGrid>) {
        self.grids.insert(normalize_sdf_key(&key.into()), grid);
    }

    pub fn insert_for_pack(&mut self, pack_id: &str, rel_key: &str, grid: Arc<LocalSdfGrid>) {
        let key = format!("{pack_id}:{}", normalize_sdf_key(rel_key));
        self.grids.insert(key, grid);
    }

    pub fn get(&self, key: &str) -> Option<&Arc<LocalSdfGrid>> {
        self.grids.get(&normalize_sdf_key(key))
    }

    pub fn get_for_pack(&self, pack_id: Option<&str>, key: &str) -> Option<&Arc<LocalSdfGrid>> {
        let norm = normalize_sdf_key(key);
        if let Some(pid) = pack_id {
            let scoped = format!("{pid}:{norm}");
            if let Some(g) = self.grids.get(&scoped) {
                return Some(g);
            }
        }
        self.grids.get(&norm)
    }

    pub fn len(&self) -> usize {
        self.grids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.grids.is_empty()
    }

    pub fn clear(&mut self) {
        self.grids.clear();
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.grids.keys().map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Arc<LocalSdfGrid>)> {
        self.grids.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Load all `.bsdf` files under `base_dir.join(sdfs_dir)` scoped to `pack_id`
    /// (keyed as `"<pack_id>:<rel_path>"`).
    pub fn load_dir_for_pack(
        &mut self,
        pack_id: &str,
        base_dir: &Path,
        sdfs_dir: &str,
    ) -> Result<usize, LocalSdfError> {
        let dir = base_dir.join(sdfs_dir);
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
                } else if path.extension().and_then(|e| e.to_str()) == Some("bsdf") {
                    let grid = LocalSdfGrid::load_from_file(&path)?;
                    let rel = path
                        .strip_prefix(base_dir)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    self.insert_for_pack(pack_id, &rel, Arc::new(grid));
                    loaded += 1;
                }
            }
        }
        Ok(loaded)
    }
}

fn normalize_sdf_key(key: &str) -> String {
    key.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

fn dims_valid(dims: [u8; 3]) -> bool {
    dims.iter()
        .all(|&d| (BSDF_MIN_DIM..=BSDF_MAX_DIM).contains(&d))
}

fn voxel_size_valid(voxel_size_mm: f32) -> bool {
    voxel_size_mm.is_finite()
        && (BSDF_MIN_VOXEL_SIZE_MM..=BSDF_MAX_VOXEL_SIZE_MM).contains(&voxel_size_mm)
}

fn origin_valid(origin_local: [f32; 3]) -> bool {
    origin_local.iter().all(|v| v.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    #[test]
    fn round_trip_16x16x16_is_4136_bytes() {
        let grid = LocalSdfGrid::bake_from_fn(
            [16, 16, 16],
            1.0,
            [-0.008, -0.008, -0.008],
            42,
            |p| p.length() - 0.005,
        )
        .expect("bake 16x16x16");

        let bytes = grid.to_bytes();
        assert_eq!(bytes.len(), 32 + 4096 + 8);
        assert_eq!(bytes.len(), 4136);
        assert_eq!(&bytes[0..4], b"BSDF");

        let decoded = LocalSdfGrid::from_bytes(&bytes).expect("decode 16x16x16");
        assert_eq!(decoded, grid);
        assert_eq!(decoded.header.parent_bone_id, 42);
        assert_eq!(decoded.header.dims, [16, 16, 16]);
        assert!((decoded.header.voxel_size_mm - 1.0).abs() < 1e-6);
    }

    #[test]
    fn round_trip_24x24x24_prop_grid() {
        let grid = LocalSdfGrid::bake_from_fn(
            [24, 24, 24],
            2.5,
            [-0.03, -0.03, -0.03],
            7,
            |p| p.length() - 0.02,
        )
        .expect("bake 24x24x24");

        let bytes = grid.to_bytes();
        assert_eq!(bytes.len(), 32 + 24 * 24 * 24 + 8);

        let decoded = LocalSdfGrid::from_bytes(&bytes).expect("decode 24x24x24");
        assert_eq!(decoded, grid);
    }

    #[test]
    fn rejects_checksum_corruption_and_invalid_header() {
        let grid = LocalSdfGrid::bake_from_fn([16, 16, 16], 1.0, [0.0, 0.0, 0.0], 1, |p| {
            p.length() - 0.005
        })
        .expect("bake");
        let valid = grid.to_bytes();

        // Checksum corruption in payload
        let mut bad_payload = valid.clone();
        bad_payload[40] ^= 0x01;
        assert!(matches!(
            LocalSdfGrid::from_bytes(&bad_payload),
            Err(LocalSdfError::ChecksumMismatch)
        ));

        // Checksum corruption in trailer
        let mut bad_trailer = valid.clone();
        let last = bad_trailer.len() - 1;
        bad_trailer[last] ^= 0xFF;
        assert!(matches!(
            LocalSdfGrid::from_bytes(&bad_trailer),
            Err(LocalSdfError::ChecksumMismatch)
        ));

        // Bad magic
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert!(matches!(
            LocalSdfGrid::from_bytes(&bad_magic),
            Err(LocalSdfError::BadMagic)
        ));

        // Unsupported version
        let mut bad_ver = valid.clone();
        bad_ver[4] = 2;
        assert!(matches!(
            LocalSdfGrid::from_bytes(&bad_ver),
            Err(LocalSdfError::UnsupportedVersion)
        ));

        // Invalid dimensions (< 4 or > 32)
        let mut bad_dim_low = valid.clone();
        bad_dim_low[8] = 3;
        assert!(matches!(
            LocalSdfGrid::from_bytes(&bad_dim_low),
            Err(LocalSdfError::InvalidDimensions)
        ));

        let mut bad_dim_high = valid.clone();
        bad_dim_high[10] = 33;
        assert!(matches!(
            LocalSdfGrid::from_bytes(&bad_dim_high),
            Err(LocalSdfError::InvalidDimensions)
        ));

        assert!(matches!(
            LocalSdfGrid::bake_from_fn([3, 16, 16], 1.0, [0.0; 3], 0, |_| 0.0),
            Err(LocalSdfError::InvalidDimensions)
        ));
        assert!(matches!(
            LocalSdfGrid::bake_from_fn([16, 16, 16], 0.1, [0.0; 3], 0, |_| 0.0),
            Err(LocalSdfError::InvalidVoxelSize)
        ));
        assert!(matches!(
            LocalSdfGrid::bake_from_fn([16, 16, 16], 1.0, [f32::NAN, 0.0, 0.0], 0, |_| 0.0),
            Err(LocalSdfError::NonFiniteOrigin)
        ));
    }

    #[test]
    fn analytical_sphere_sdf_accuracy() {
        let radius = 0.008_f32;
        let grid = LocalSdfGrid::bake_from_fn(
            [24, 24, 24],
            1.0,
            [-0.0115, -0.0115, -0.0115],
            3,
            |p| p.length() - radius,
        )
        .expect("bake sphere");

        // Out-of-bounds returns None
        assert!(grid.sample_local(Vec3::new(0.02, 0.0, 0.0)).is_none());
        assert!(grid.sample_local(Vec3::new(f32::NAN, 0.0, 0.0)).is_none());

        let test_points = [
            // Interior
            Vec3::new(0.004, 0.003, 0.002),
            Vec3::new(-0.0035, 0.0035, -0.003),
            // Surface
            Vec3::new(0.008, 0.0, 0.0),
            Vec3::new(0.0048, 0.0064, 0.0),
            Vec3::new(0.00462, 0.00462, 0.00462),
            // Exterior
            Vec3::new(0.009, 0.003, 0.002),
            Vec3::new(0.0, -0.010, 0.0),
            Vec3::new(-0.006, -0.006, 0.004),
        ];

        for p in test_points {
            let sample = grid.sample_local(p).expect("in-bounds sample");
            let exact_d = p.length() - radius;
            let dist_err_mm = (sample.signed_distance_m - exact_d).abs() * 1000.0;
            assert!(
                dist_err_mm < 1.5,
                "point {p:?}: distance error {dist_err_mm} mm >= 1.5 mm"
            );

            let exact_n = p.normalize();
            let dot = sample.normal_local.dot(exact_n).clamp(-1.0, 1.0);
            let angle_deg = dot.acos().to_degrees();
            assert!(
                angle_deg < 5.0,
                "point {p:?}: normal error {angle_deg} deg >= 5 deg"
            );
        }

        // World-space transform round-trip
        let bone_tf = TransformPod::from_glam(
            Vec3::new(1.5, -2.0, 0.8),
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        );
        let p_local = Vec3::new(0.008, 0.0, 0.0);
        let p_world = bone_tf.position_vec3() + bone_tf.rotation_quat() * p_local;
        let (d_world, n_world) = grid
            .sample_world(bone_tf, p_world)
            .expect("world sample");
        assert!((d_world * 1000.0).abs() < 1.5);
        let expected_n_world = bone_tf.rotation_quat() * Vec3::X;
        assert!(n_world.dot(expected_n_world).clamp(-1.0, 1.0).acos().to_degrees() < 5.0);
    }

    #[test]
    fn library_pack_scoping() {
        let mut lib = LocalSdfLibrary::new();
        let grid = Arc::new(
            LocalSdfGrid::bake_from_fn([8, 8, 8], 1.0, [0.0; 3], 1, |p| p.length()).unwrap(),
        );
        lib.insert_for_pack("pack_a", "./sdfs/torso.bsdf", Arc::clone(&grid));
        assert!(lib.get_for_pack(Some("pack_a"), "sdfs/torso.bsdf").is_some());
        assert!(lib.get_for_pack(Some("pack_b"), "sdfs/torso.bsdf").is_none());
    }

    #[test]
    fn sample_world_scaled_non_biped_prop_and_nan_guards() {
        // Non-biped prop (parent_bone_id = 700): sphere of radius 0.008 m in local space.
        let radius = 0.008_f32;
        let grid = LocalSdfGrid::bake_from_fn(
            [25, 25, 25],
            1.0,
            [-0.012, -0.012, -0.012],
            700,
            |p| p.length() - radius,
        )
        .unwrap();

        let prop_world = TransformPod::from_glam(
            Vec3::new(1.0, 2.0, 0.5),
            Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
        );
        let s = 2.0_f32;
        // At 2x scale, surface along local +X (which rotates to world +Y) is at 0.016 m.
        let p_surface = prop_world.position_vec3() + Vec3::new(0.0, 0.016, 0.0);
        let (d_surf, n_surf) = grid
            .sample_world_scaled(prop_world, s, p_surface)
            .expect("scaled surface sample");
        assert!((d_surf * 1000.0).abs() < 2.0, "d_surf={d_surf}");
        assert!(n_surf.dot(Vec3::Y) > 0.98, "n_surf={n_surf:?}");

        // Outside surface by +0.004 m (total 0.020 m -> local 0.010 m -> local dist +0.002 m -> scaled +0.004 m)
        let p_outside = prop_world.position_vec3() + Vec3::new(0.0, 0.020, 0.0);
        let (d_out, _) = grid
            .sample_world_scaled(prop_world, s, p_outside)
            .expect("scaled outside sample");
        assert!((d_out - 0.004).abs() < 0.0015, "d_out={d_out}");

        // NaN / zero / negative scale guards
        assert!(grid.sample_world_scaled(prop_world, f32::NAN, p_surface).is_none());
        assert!(grid.sample_world_scaled(prop_world, 0.0, p_surface).is_none());
        assert!(grid.sample_world_scaled(prop_world, -1.0, p_surface).is_none());
        assert!(grid
            .sample_world_scaled(prop_world, s, Vec3::splat(f32::NAN))
            .is_none());
    }

    #[test]
    fn to_bytes_validates_voxel_count_matches_dims() {
        let malformed = LocalSdfGrid {
            header: LocalSdfHeader {
                dims: [8, 8, 8],
                ..LocalSdfHeader::default()
            },
            voxels: vec![0i8; 10],
        };
        assert!(matches!(
            malformed.try_to_bytes(),
            Err(LocalSdfError::SizeMismatch)
        ));
        let panicked = std::panic::catch_unwind(|| malformed.to_bytes()).is_err();
        assert!(panicked, "to_bytes must reject mismatched voxels.len()");
    }
}
