use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum permitted VFS file size read from disk or virtual memory (64 MiB).
pub const MAX_VFS_FILE_BYTES: usize = 64 * 1024 * 1024;

/// Errors emitted while validating or resolving virtual filesystem mounts.
#[derive(Debug, Error)]
pub enum VfsError {
    #[error("invalid or duplicate preloaded path `{0}`")]
    InvalidPreload(String),
    #[error("virtual path cannot be empty")]
    EmptyVirtualPath,
    #[error("unsafe virtual path `{0}`: traversal, leading slash, drive prefix, or NUL rejected")]
    UnsafeVirtualPath(String),
    #[error("unsafe relative source path `{0}`")]
    UnsafeSourcePath(String),
    #[error("VFS file `{path}` exceeds MAX_VFS_FILE_BYTES ({max_bytes} bytes)")]
    FileTooLarge { path: String, max_bytes: usize },
    #[error("VFS I/O error reading `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// Normalize a RAGE virtual path (for example `common:/data/handling.meta` or `update:/x64/dlc.rpf`).
/// Lowercases, replaces `\` with `/`, and strictly rejects empty paths, `..`, leading `/`,
/// Windows drive prefixes (like `C:\` outside known RAGE protocol prefixes `common:/` etc.),
/// and embedded NUL bytes.
pub fn normalize_virtual_path(raw: &str) -> Result<String, VfsError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VfsError::EmptyVirtualPath);
    }
    if trimmed.contains('\0') {
        return Err(VfsError::UnsafeVirtualPath(raw.to_string()));
    }
    let normalized = trimmed.replace('\\', "/").to_ascii_lowercase();
    if normalized.starts_with('/') {
        return Err(VfsError::UnsafeVirtualPath(raw.to_string()));
    }

    // Separate optional multi-character RAGE virtual device prefix (`common:/`, `platform:/`, `update:/`, etc.)
    // while strictly rejecting 1-letter Windows drive letters (`c:/`, `d:...`).
    let rest = if let Some(idx) = normalized.find(":/") {
        let prefix = &normalized[..idx];
        if prefix.len() <= 1
            || !prefix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(VfsError::UnsafeVirtualPath(raw.to_string()));
        }
        &normalized[idx + 2..]
    } else if normalized.contains(':') {
        return Err(VfsError::UnsafeVirtualPath(raw.to_string()));
    } else {
        normalized.as_str()
    };

    if rest.is_empty() {
        return Err(VfsError::UnsafeVirtualPath(raw.to_string()));
    }
    let mut saw_segment = false;
    for seg in rest.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(VfsError::UnsafeVirtualPath(raw.to_string()));
        }
        saw_segment = true;
    }
    if !saw_segment {
        return Err(VfsError::UnsafeVirtualPath(raw.to_string()));
    }
    Ok(normalized)
}

/// Validate a pack-relative asset path, rejecting traversal (`..`), rooted paths, and NUL bytes.
pub fn validate_relative_source_path(raw: &str) -> Result<PathBuf, VfsError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(VfsError::UnsafeSourcePath(raw.to_string()));
    }
    // Also reject raw Windows drive prefixes (`C:\...`) uniformly on all host OSes.
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(VfsError::UnsafeSourcePath(raw.to_string()));
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(VfsError::UnsafeSourcePath(raw.to_string()));
    }
    let normalized = trimmed.replace('\\', "/");
    let p = Path::new(&normalized);
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(c) => out.push(c),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(VfsError::UnsafeSourcePath(raw.to_string()));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(VfsError::UnsafeSourcePath(raw.to_string()));
    }
    Ok(out)
}

/// Declarative virtual asset mount entry in `manifest.toml` (`[[vfs_mounts]]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfsMountSpec {
    pub virtual_path: String,
    pub source_path: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub format: Option<String>,
}

/// Backing storage origin for a resolved VFS asset entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VfsOrigin {
    FilePath(PathBuf),
    VirtualBytes(Vec<u8>),
    /// Immutable bytes shared with the streaming device for this generation.
    Preloaded(std::sync::Arc<[u8]>),
}

/// Resolved virtual mount record tracked inside a [`VfsMountSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfsMountEntry {
    pub normalized_path: String,
    pub owner_pack: String,
    pub priority: i32,
    pub order_index: usize,
    pub format: Option<String>,
    pub origin: VfsOrigin,
}

/// Recorded virtual path collision where a higher-priority mount shadowed an earlier one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VfsConflict {
    pub normalized_path: String,
    pub winner_pack: String,
    pub overridden_pack: String,
}

/// Immutable, thread-safe snapshot of all virtual filesystem mounts for read-only lookup during
/// load/parse time via `fiDevice` hooks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VfsMountSnapshot {
    pub entries: BTreeMap<String, VfsMountEntry>,
    pub conflicts: Vec<VfsConflict>,
}

impl VfsMountSnapshot {
    /// Returns the number of mounted virtual paths.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no virtual paths are mounted.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Resolve the active [`VfsMountEntry`] for `virtual_path`, normalizing safely first.
    pub fn lookup(&self, virtual_path: &str) -> Result<Option<&VfsMountEntry>, VfsError> {
        let key = normalize_virtual_path(virtual_path)?;
        Ok(self.entries.get(&key))
    }

    /// Read the bytes for `virtual_path` if mounted (enforcing [`MAX_VFS_FILE_BYTES`]).
    pub fn read_virtual(&self, virtual_path: &str) -> Result<Option<Vec<u8>>, VfsError> {
        let Some(entry) = self.lookup(virtual_path)? else {
            return Ok(None);
        };
        match &entry.origin {
            VfsOrigin::Preloaded(bytes) => Ok(Some(bytes.to_vec())),
            VfsOrigin::VirtualBytes(bytes) => {
                if bytes.len() > MAX_VFS_FILE_BYTES {
                    return Err(VfsError::FileTooLarge {
                        path: entry.normalized_path.clone(),
                        max_bytes: MAX_VFS_FILE_BYTES,
                    });
                }
                Ok(Some(bytes.clone()))
            }
            VfsOrigin::FilePath(path) => {
                let file = fs::File::open(path).map_err(|source| VfsError::Io {
                    path: path.display().to_string(),
                    source,
                })?;
                let expected = file
                    .metadata()
                    .map_err(|source| VfsError::Io {
                        path: path.display().to_string(),
                        source,
                    })?
                    .len();
                let mut buf = Vec::new();
                let limit = (MAX_VFS_FILE_BYTES as u64).saturating_add(1);
                file.take(limit)
                    .read_to_end(&mut buf)
                    .map_err(|source| VfsError::Io {
                        path: path.display().to_string(),
                        source,
                    })?;
                if buf.len() > MAX_VFS_FILE_BYTES {
                    return Err(VfsError::FileTooLarge {
                        path: path.display().to_string(),
                        max_bytes: MAX_VFS_FILE_BYTES,
                    });
                }
                if buf.len() as u64 != expected {
                    return Err(VfsError::Io {
                        path: path.display().to_string(),
                        source: std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "file length changed during preload",
                        ),
                    });
                }
                Ok(Some(buf))
            }
        }
    }
}

/// Deterministic builder accumulating pack mounts & in-memory patched blobs in `(priority, pack_order)`.
#[derive(Debug, Default)]
pub struct VfsMountBuilder {
    candidates: Vec<VfsMountEntry>,
    next_order: usize,
}

impl VfsMountBuilder {
    /// Create a new empty VFS mount builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stage a loose file from a pack directory onto `virtual_path`.
    pub fn mount_pack_file(
        &mut self,
        owner_pack: impl Into<String>,
        pack_dir: &Path,
        spec: &VfsMountSpec,
    ) -> Result<(), VfsError> {
        let norm = normalize_virtual_path(&spec.virtual_path)?;
        let rel = validate_relative_source_path(&spec.source_path)?;
        let full_path = pack_dir.join(rel);
        let order_index = self.next_order;
        self.next_order += 1;
        self.candidates.push(VfsMountEntry {
            normalized_path: norm,
            owner_pack: owner_pack.into(),
            priority: spec.priority,
            order_index,
            format: spec.format.clone(),
            origin: VfsOrigin::FilePath(full_path),
        });
        Ok(())
    }

    /// Stage an in-memory patched or generated asset blob onto `virtual_path`.
    pub fn mount_virtual_bytes(
        &mut self,
        owner_pack: impl Into<String>,
        virtual_path: &str,
        priority: i32,
        format: Option<String>,
        bytes: Vec<u8>,
    ) -> Result<(), VfsError> {
        let norm = normalize_virtual_path(virtual_path)?;
        if bytes.len() > MAX_VFS_FILE_BYTES {
            return Err(VfsError::FileTooLarge {
                path: norm,
                max_bytes: MAX_VFS_FILE_BYTES,
            });
        }
        let order_index = self.next_order;
        self.next_order += 1;
        self.candidates.push(VfsMountEntry {
            normalized_path: norm,
            owner_pack: owner_pack.into(),
            priority,
            order_index,
            format,
            origin: VfsOrigin::VirtualBytes(bytes),
        });
        Ok(())
    }

    /// Build the final priority-resolved [`VfsMountSnapshot`], recording shadowed mounts as [`VfsConflict`].
    pub fn build(mut self) -> VfsMountSnapshot {
        self.candidates.sort_by(|a, b| {
            a.normalized_path
                .cmp(&b.normalized_path)
                .then_with(|| a.priority.cmp(&b.priority))
                .then_with(|| a.order_index.cmp(&b.order_index))
        });

        let mut entries: BTreeMap<String, VfsMountEntry> = BTreeMap::new();
        let mut conflicts = Vec::new();
        for cand in self.candidates {
            if let Some(prev) = entries.insert(cand.normalized_path.clone(), cand.clone()) {
                conflicts.push(VfsConflict {
                    normalized_path: cand.normalized_path,
                    winner_pack: cand.owner_pack,
                    overridden_pack: prev.owner_pack,
                });
            }
        }
        VfsMountSnapshot { entries, conflicts }
    }
}
