use std::{
    collections::BTreeMap,
    sync::{Arc, RwLock},
};

use crate::{
    delta::{patch_rage_xml_preserving_tree, MetaDocument, MetaPatchSpec},
    mount::{normalize_virtual_path, VfsError, VfsMountSnapshot, VfsOrigin, MAX_VFS_FILE_BYTES},
};

// Private, synthetic byte transport probe. Only the identifier and candidate
// version reference RSC8. Everything after them is a Backlot marker, never
// interpreted as flags, page sizes or a loadable drawable.
const CONTROL_PATH: &str = "backlot:/controls/asset-consumption-v1.bin";
const CONTROL_PREFIX: &[u8] = b"RSC8\xa2BACKLOT-PROBE\x01";

/// Legacy RSC7 fixture magic (`"RSC7"` little-endian `u32`).
pub const RSC7_MAGIC: u32 = 0x3743_5352;

/// Legacy RSC7 page estimates. Never use these for RDR2 registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rsc7PageInfo {
    pub version: u32,
    pub system_flags: u32,
    pub graphics_flags: u32,
    pub virtual_size_bytes: usize,
    pub physical_size_bytes: usize,
}

fn decode_rsc7_segment_size(flags: u32) -> usize {
    // RAGE RSC7 page descriptor encoding:
    // - bits 28..31 select base page shift `0x2000 >> (4 - shift_idx)` or `0x2000 << ...`
    // - bits 0..27 encode leaf-to-large page counts across buckets.
    let base_shift = 0x2000usize << ((flags >> 28) & 0xF).min(8);
    let n1 = (flags & 0x7F) as usize;
    let n2 = ((flags >> 7) & 0x3F) as usize;
    let n4 = ((flags >> 13) & 0x1F) as usize;
    let n8 = ((flags >> 18) & 0xF) as usize;
    let n16 = ((flags >> 22) & 0x7) as usize;
    let n32 = ((flags >> 25) & 0x7) as usize;
    let pages = n1 + n2 * 2 + n4 * 4 + n8 * 8 + n16 * 16 + n32 * 32;
    pages.saturating_mul(base_shift).max(base_shift)
}

/// Clean-room RSC7 header parser extracting virtual + physical allocation sizes from raw bytes.
pub fn parse_rsc7_header(bytes: &[u8]) -> Option<Rsc7PageInfo> {
    if bytes.len() < 16 {
        return None;
    }
    let magic = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    if magic != RSC7_MAGIC {
        return None;
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let system_flags = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let graphics_flags = u32::from_le_bytes(bytes[12..16].try_into().ok()?);
    Some(Rsc7PageInfo {
        version,
        system_flags,
        graphics_flags,
        virtual_size_bytes: decode_rsc7_segment_size(system_flags),
        physical_size_bytes: decode_rsc7_segment_size(graphics_flags),
    })
}

/// Deferred `.meta`/`.ymt`/`.xml` patch rule applied lazily at `BacklotFiDevice::open_with_base`
/// over real RAGE base bytes so unmounted vanilla files are never shadowed by empty docs.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingMetaPatchRule {
    pub virtual_path: String,
    pub pack_id: String,
    pub patch: MetaPatchSpec,
}

#[derive(Debug, Clone)]
struct FiDeviceOpenHandle {
    bytes: Arc<[u8]>,
    rsc7: Option<Rsc7PageInfo>,
}

#[derive(Debug, Default)]
struct FiDeviceState {
    generation: u64,
    preloaded_files: BTreeMap<String, Arc<[u8]>>,
    lazy_patches: BTreeMap<String, Vec<PendingMetaPatchRule>>,
    lazy_cache: BTreeMap<String, Arc<[u8]>>,
    open_handles: BTreeMap<u64, FiDeviceOpenHandle>,
    next_handle_id: u64,
}

/// Host-side `fiDevice` bridge serving immutable preloaded pack overrides and lazy
/// open-time XML/JSON delta patches for RAGE `pgStreamer` worker threads without `fs::File::open`
/// stalls on streaming threads.
#[derive(Debug, Default)]
pub struct BacklotFiDevice {
    inner: RwLock<FiDeviceState>,
}

impl BacklotFiDevice {
    /// Construct an empty [`BacklotFiDevice`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild immutable `Arc<[u8]>` buffers from `snapshot` + deferred `lazy_patches` strictly on
    /// the host/mount thread (outside RAGE `pgStreamer` `ReadBulk` workers).
    pub fn rebuild_from_snapshot(
        &self,
        snapshot: &VfsMountSnapshot,
        lazy_patches: BTreeMap<String, Vec<PendingMetaPatchRule>>,
    ) -> Result<usize, VfsError> {
        self.publish(snapshot.clone(), lazy_patches)
            .map(|snapshot| snapshot.len())
    }

    /// Freeze loose files before swapping. The returned snapshot and device share
    /// the exact same bytes even if the next pack edit overwrites a loose file.
    pub fn publish(
        &self,
        mut snapshot: VfsMountSnapshot,
        lazy_patches: BTreeMap<String, Vec<PendingMetaPatchRule>>,
    ) -> Result<VfsMountSnapshot, VfsError> {
        for conflict in &snapshot.conflicts {
            if conflict.winner_pack == conflict.overridden_pack
                || conflict.normalized_path == CONTROL_PATH
            {
                return Err(VfsError::InvalidPreload(conflict.normalized_path.clone()));
            }
        }
        let mut preloaded = BTreeMap::new();
        for (path, entry) in &snapshot.entries {
            if normalize_virtual_path(path)? != *path || entry.normalized_path != *path {
                return Err(VfsError::InvalidPreload(path.clone()));
            }
            let bytes: Arc<[u8]> = match &entry.origin {
                VfsOrigin::Preloaded(raw) => Arc::clone(raw),
                VfsOrigin::VirtualBytes(raw) if raw.len() > MAX_VFS_FILE_BYTES => {
                    return Err(VfsError::FileTooLarge {
                        path: path.clone(),
                        max_bytes: MAX_VFS_FILE_BYTES,
                    });
                }
                VfsOrigin::VirtualBytes(raw) => Arc::from(raw.as_slice()),
                VfsOrigin::FilePath(_) => snapshot
                    .read_virtual(path)?
                    .ok_or_else(|| VfsError::InvalidPreload(path.clone()))?
                    .into(),
            };
            if bytes.len() > MAX_VFS_FILE_BYTES {
                return Err(VfsError::FileTooLarge {
                    path: path.clone(),
                    max_bytes: MAX_VFS_FILE_BYTES,
                });
            }
            if path == CONTROL_PATH
                && (bytes.len() != CONTROL_PREFIX.len() + 1 || !bytes.starts_with(CONTROL_PREFIX))
            {
                return Err(VfsError::InvalidPreload(path.clone()));
            }
            preloaded.insert(path.clone(), bytes);
        }
        for (path, entry) in &mut snapshot.entries {
            entry.origin = VfsOrigin::Preloaded(Arc::clone(&preloaded[path]));
        }

        let mut normalized_lazy: BTreeMap<String, Vec<PendingMetaPatchRule>> = BTreeMap::new();
        for (raw_path, rules) in lazy_patches {
            let norm = normalize_virtual_path(&raw_path)?;
            if preloaded.contains_key(&norm)
                || normalized_lazy.insert(norm.clone(), rules).is_some()
            {
                return Err(VfsError::InvalidPreload(norm));
            }
        }

        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.preloaded_files = preloaded;
        guard.lazy_patches = normalized_lazy;
        guard.lazy_cache.clear();
        guard.generation = guard.generation.wrapping_add(1);
        Ok(snapshot)
    }

    /// Returns `true` if `virtual_path` has either a preloaded VFS override or lazy meta patches.
    pub fn has_override_or_patch(&self, virtual_path: &str) -> bool {
        let Ok(norm) = normalize_virtual_path(virtual_path) else {
            return false;
        };
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.preloaded_files.contains_key(&norm) || guard.lazy_patches.contains_key(&norm)
    }

    /// Number of eagerly preloaded override blobs ready for zero-alloc `read_bulk`.
    pub fn mounted_count(&self) -> usize {
        self.inner
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .preloaded_files
            .len()
    }

    /// Virtual paths registered for lazy open-time meta patching over native RAGE bytes.
    pub fn lazy_patch_paths(&self) -> Vec<String> {
        self.inner
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .lazy_patches
            .keys()
            .cloned()
            .collect()
    }

    /// Active open file handle count.
    pub fn open_handle_count(&self) -> usize {
        self.inner
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .open_handles
            .len()
    }

    /// Open `virtual_path`, returning `Ok(Some(handle_id))` when mounted or lazily patched.
    ///
    /// If `virtual_path` is NOT mounted directly in `preloaded_files` but has registered lazy
    /// patches, `read_base_bytes()` is invoked to fetch RAGE's native `.ymt`/`.meta` bytes so
    /// patches compose cleanly without shadowing unmounted base files with empty documents.
    pub fn open_with_base(
        &self,
        virtual_path: &str,
        read_base_bytes: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<Option<u64>, VfsError> {
        let norm = normalize_virtual_path(virtual_path)?;

        // Fast read-only hit for already-preloaded or already-cached blobs.
        let (generation, rules, cached_hit) = {
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poison| poison.into_inner());
            let blob = guard
                .preloaded_files
                .get(&norm)
                .or_else(|| guard.lazy_cache.get(&norm))
                .cloned();
            let rules = if blob.is_none() {
                guard.lazy_patches.get(&norm).cloned()
            } else {
                None
            };
            (guard.generation, rules, blob)
        };

        let resolved: Arc<[u8]> = if let Some(hit) = cached_hit {
            hit
        } else if let Some(rules) = rules {
            let Some(base_bytes) = read_base_bytes() else {
                return Ok(None);
            };
            let patched = apply_rules_to_base_bytes(&base_bytes, &rules);
            let arc_bytes: Arc<[u8]> = Arc::from(patched.into_boxed_slice());
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poison| poison.into_inner());
            if guard.generation != generation {
                return Ok(None);
            }
            guard
                .lazy_cache
                .insert(norm.clone(), Arc::clone(&arc_bytes));
            arc_bytes
        } else {
            return Ok(None);
        };

        let rsc7 = parse_rsc7_header(&resolved);
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poison| poison.into_inner());
        if guard.generation != generation {
            return Ok(None);
        }
        guard.next_handle_id = guard.next_handle_id.wrapping_add(1).max(1);
        let hid = guard.next_handle_id;
        guard.open_handles.insert(
            hid,
            FiDeviceOpenHandle {
                bytes: resolved,
                rsc7,
            },
        );
        Ok(Some(hid))
    }

    /// Open a preloaded override path with zero callback needed (`None` if only lazy base-patched).
    pub fn open_preloaded(&self, virtual_path: &str) -> Result<Option<u64>, VfsError> {
        self.open_with_base(virtual_path, || None)
    }

    /// Zero-allocation chunk read matching `rage::fiDevice::ReadBulk(handle, offset, dst, len)`.
    pub fn read_bulk(&self, handle_id: u64, offset: u64, dst: &mut [u8]) -> usize {
        self.read_chunk(handle_id, offset, dst, false)
    }

    /// Read a nonempty control block without touching the destination on truncation.
    /// This verifies host-side transport only.
    pub fn read_exact_bulk(&self, handle_id: u64, offset: u64, dst: &mut [u8]) -> bool {
        !dst.is_empty() && self.read_chunk(handle_id, offset, dst, true) == dst.len()
    }

    fn read_chunk(&self, handle_id: u64, offset: u64, dst: &mut [u8], exact: bool) -> usize {
        if dst.is_empty() {
            return 0;
        }
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(handle) = guard.open_handles.get(&handle_id) else {
            return 0;
        };
        let off = usize::try_from(offset).unwrap_or(usize::MAX);
        let Some(src) = handle.bytes.get(off..) else {
            return 0;
        };
        if exact && src.len() < dst.len() {
            return 0;
        }
        let count = src.len().min(dst.len());
        dst[..count].copy_from_slice(&src[..count]);
        count
    }

    /// Total byte length reported by `rage::fiDevice::Size`.
    pub fn file_size(&self, handle_id: u64) -> Option<usize> {
        self.inner
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .open_handles
            .get(&handle_id)
            .map(|h| h.bytes.len())
    }

    /// Legacy RSC7 page estimates for offline inspection only.
    pub fn rsc7_info(&self, handle_id: u64) -> Option<Rsc7PageInfo> {
        self.inner
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .open_handles
            .get(&handle_id)
            .and_then(|h| h.rsc7)
    }

    /// Close an open handle (`rage::fiDevice::Close`).
    pub fn close(&self, handle_id: u64) -> bool {
        self.inner
            .write()
            .unwrap_or_else(|poison| poison.into_inner())
            .open_handles
            .remove(&handle_id)
            .is_some()
    }
}

fn apply_rules_to_base_bytes(base_bytes: &[u8], rules: &[PendingMetaPatchRule]) -> Vec<u8> {
    if rules.is_empty() {
        return base_bytes.to_vec();
    }
    let refs: Vec<(&str, &MetaPatchSpec)> = rules
        .iter()
        .map(|r| (r.pack_id.as_str(), &r.patch))
        .collect();
    let txt = String::from_utf8_lossy(base_bytes);
    let trimmed = txt.trim_start();
    if trimmed.starts_with('<') {
        if let Ok((patched_xml, _)) = patch_rage_xml_preserving_tree(&txt, &refs) {
            return patched_xml.into_bytes();
        }
    } else if trimmed.starts_with('{') {
        if let Ok(mut doc) = MetaDocument::from_json_bytes(base_bytes) {
            let _ = doc.apply_patches(&refs);
            if let Ok(encoded) = doc.to_json_bytes() {
                return encoded;
            }
        }
    } else if let Ok(mut doc) = MetaDocument::from_toml_str(&txt) {
        let _ = doc.apply_patches(&refs);
        if let Ok(toml_txt) = doc.to_toml_string() {
            return toml_txt.into_bytes();
        }
    }
    base_bytes.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VfsMountBuilder;

    fn control(markers: &[u8]) -> VfsMountSnapshot {
        let mut builder = VfsMountBuilder::new();
        for marker in markers {
            let mut raw = CONTROL_PREFIX.to_vec();
            raw.push(*marker);
            builder
                .mount_virtual_bytes("probe", CONTROL_PATH, 0, None, raw)
                .unwrap();
        }
        builder.build()
    }

    #[test]
    fn control_preload_rejects_duplicates_versions_and_short_reads() {
        let device = BacklotFiDevice::new();
        device.publish(control(&[1]), BTreeMap::new()).unwrap();
        assert!(device.publish(control(&[1, 2]), BTreeMap::new()).is_err());
        for i in [3, 4, CONTROL_PREFIX.len()] {
            let mut invalid = control(&[2]);
            let VfsOrigin::VirtualBytes(raw) =
                &mut invalid.entries.get_mut(CONTROL_PATH).unwrap().origin
            else {
                unreachable!()
            };
            if i == CONTROL_PREFIX.len() {
                raw.pop();
            } else {
                raw[i] = 0;
            }
            assert!(device.publish(invalid, BTreeMap::new()).is_err());
        }
        let old = device.open_preloaded(CONTROL_PATH).unwrap().unwrap();
        assert!(device.rsc7_info(old).is_none());
        let offset = CONTROL_PREFIX.len() as u64;
        let mut buf = [9; 2];
        assert!(!device.read_exact_bulk(old, offset, &mut buf));
        assert!(!device.read_exact_bulk(old, u64::MAX, &mut buf));
        assert_eq!(device.read_bulk(old, u64::MAX, &mut buf), 0);
        assert_eq!(buf, [9; 2]);
        assert_eq!(device.read_bulk(old, offset, &mut buf), 1);
        assert_eq!(buf, [1, 9]);
        device.publish(control(&[2]), BTreeMap::new()).unwrap();
        let new = device.open_preloaded(CONTROL_PATH).unwrap().unwrap();
        device
            .publish(VfsMountSnapshot::default(), BTreeMap::new())
            .unwrap();
        assert_eq!(device.open_preloaded(CONTROL_PATH).unwrap(), None);
        assert_eq!(
            device
                .open_with_base("common:/unrelated", || panic!("miss"))
                .unwrap(),
            None
        );
        for (handle, marker) in [(old, 1), (new, 2)] {
            assert!(device.read_exact_bulk(handle, offset, &mut buf[..1]));
            assert_eq!(buf, [marker, 9]);
            assert!(device.close(handle));
            assert_eq!(device.read_bulk(handle, 0, &mut buf), 0);
            assert!(!device.close(handle));
        }
        assert_eq!(device.open_handle_count(), 0);
    }

    #[test]
    fn stale_lazy_callback_cannot_repopulate_cache_after_unmount() {
        let device = BacklotFiDevice::new();
        let path = "common:/test.meta";
        let lazy = BTreeMap::from([(path.to_string(), vec![])]);
        device.publish(VfsMountSnapshot::default(), lazy).unwrap();
        let pending = device.open_with_base(path, || {
            device
                .publish(VfsMountSnapshot::default(), BTreeMap::new())
                .unwrap();
            Some(b"{}".to_vec())
        });
        assert_eq!(pending.unwrap(), None);
        assert_eq!(device.open_preloaded(path).unwrap(), None);
        assert_eq!(device.open_handle_count(), 0);
    }
}
