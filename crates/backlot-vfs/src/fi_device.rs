use std::{
    collections::BTreeMap,
    sync::{Arc, RwLock},
};

use crate::{
    delta::{patch_rage_xml_preserving_tree, MetaDocument, MetaPatchSpec},
    mount::{normalize_virtual_path, VfsError, VfsMountSnapshot, VfsOrigin, MAX_VFS_FILE_BYTES},
};

/// RAGE 7/8/9 resource stream container magic (`"RSC7"` little-endian `u32`).
pub const RSC7_MAGIC: u32 = 0x3743_5352;

/// Decoded RSC7 virtual and physical page requirements for `CStreaming::strStreamingInfo`.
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
    preloaded_files: BTreeMap<String, Arc<[u8]>>,
    lazy_patches: BTreeMap<String, Vec<PendingMetaPatchRule>>,
    lazy_cache: BTreeMap<String, Arc<[u8]>>,
    open_handles: BTreeMap<u64, FiDeviceOpenHandle>,
    next_handle_id: u64,
}

/// Zero-alloc runtime `fiDevice` bridge serving immutable preloaded pack overrides and lazy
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
        let mut preloaded = BTreeMap::new();
        for (norm_path, entry) in &snapshot.entries {
            let bytes: Arc<[u8]> = match &entry.origin {
                VfsOrigin::VirtualBytes(raw) => {
                    if raw.len() > MAX_VFS_FILE_BYTES {
                        return Err(VfsError::FileTooLarge {
                            path: norm_path.clone(),
                            max_bytes: MAX_VFS_FILE_BYTES,
                        });
                    }
                    Arc::from(raw.as_slice())
                }
                VfsOrigin::FilePath(_) => {
                    let Some(raw) = snapshot.read_virtual(norm_path)? else {
                        continue;
                    };
                    Arc::from(raw.into_boxed_slice())
                }
            };
            preloaded.insert(norm_path.clone(), bytes);
        }

        let mut normalized_lazy: BTreeMap<String, Vec<PendingMetaPatchRule>> = BTreeMap::new();
        for (raw_path, rules) in lazy_patches {
            let norm = normalize_virtual_path(&raw_path)?;
            normalized_lazy.insert(norm, rules);
        }

        let loaded_count = preloaded.len();
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.preloaded_files = preloaded;
        guard.lazy_patches = normalized_lazy;
        guard.lazy_cache.clear();
        Ok(loaded_count)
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
        let (has_lazy, cached_hit) = {
            let guard = self
                .inner
                .read()
                .unwrap_or_else(|poison| poison.into_inner());
            let blob = guard
                .preloaded_files
                .get(&norm)
                .or_else(|| guard.lazy_cache.get(&norm))
                .cloned();
            (guard.lazy_patches.contains_key(&norm), blob)
        };

        let resolved: Arc<[u8]> = if let Some(hit) = cached_hit {
            hit
        } else if has_lazy {
            let Some(base_bytes) = read_base_bytes() else {
                return Ok(None);
            };
            let rules = {
                let guard = self
                    .inner
                    .read()
                    .unwrap_or_else(|poison| poison.into_inner());
                guard.lazy_patches.get(&norm).cloned().unwrap_or_default()
            };
            let patched = apply_rules_to_base_bytes(&base_bytes, &rules);
            let arc_bytes: Arc<[u8]> = Arc::from(patched.into_boxed_slice());
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poison| poison.into_inner());
            guard.lazy_cache.insert(norm.clone(), Arc::clone(&arc_bytes));
            arc_bytes
        } else {
            return Ok(None);
        };

        let rsc7 = parse_rsc7_header(&resolved);
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poison| poison.into_inner());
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
        if off >= handle.bytes.len() {
            return 0;
        }
        let avail = handle.bytes.len() - off;
        let copy_len = avail.min(dst.len());
        dst[..copy_len].copy_from_slice(&handle.bytes[off..off + copy_len]);
        copy_len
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

    /// Decoded RSC7 virtual + physical page sizes for `CStreaming::strStreamingInfo` registration.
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
