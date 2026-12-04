use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use backlot_plugin_abi::{ABI_MAJOR, ABI_MINOR};
use backlot_sdk::load_plugin_manifest_bounded;
use backlot_stage::{lint_manifest, parse_manifest_toml, LintSeverity};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};

const MAX_INDEX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MOD_INSTALL_BYTES: u64 = 256 * 1024 * 1024;

/// Incremental pure-Rust RFC 6234 SHA-256 implementation (`unsafe_code = "deny"` compliant).
#[derive(Debug, Clone)]
pub struct Sha256 {
    state: [u32; 8],
    bit_len: u64,
    buffer: [u8; 64],
    buf_len: usize,
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            bit_len: 0,
            buffer: [0u8; 64],
            buf_len: 0,
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*chunk);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }

    pub fn update(&mut self, mut input: &[u8]) {
        self.bit_len = self.bit_len.wrapping_add((input.len() as u64).wrapping_mul(8));
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(input.len());
            self.buffer[self.buf_len..self.buf_len + take].copy_from_slice(&input[..take]);
            self.buf_len += take;
            input = &input[take..];
            if self.buf_len == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while input.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&input[..64]);
            self.compress(&block);
            input = &input[64..];
        }
        if !input.is_empty() {
            self.buffer[..input.len()].copy_from_slice(input);
            self.buf_len = input.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let total_bits = self.bit_len;
        let mut pad = [0u8; 64];
        pad[0] = 0x80;
        let rem = self.buf_len;
        if rem < 56 {
            let pad_len = 56 - rem;
            self.buffer[rem..56].copy_from_slice(&pad[..pad_len]);
            self.buffer[56..64].copy_from_slice(&total_bits.to_be_bytes());
            let block = self.buffer;
            self.compress(&block);
        } else {
            let pad_len = 64 - rem;
            self.buffer[rem..64].copy_from_slice(&pad[..pad_len]);
            let first = self.buffer;
            self.compress(&first);
            let mut second = [0u8; 64];
            second[56..64].copy_from_slice(&total_bits.to_be_bytes());
            self.compress(&second);
        }
        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(char::from(HEX[usize::from(b >> 4)]));
        s.push(char::from(HEX[usize::from(b & 0x0F)]));
    }
    s
}

pub fn hex_decode(raw: &str) -> Result<Vec<u8>, StoreError> {
    let s = raw.trim();
    if !s.len().is_multiple_of(2) {
        return Err(StoreError::InvalidFormat("hex string has odd length".into()));
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, StoreError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(10 + (b - b'a')),
        b'A'..=b'F' => Ok(10 + (b - b'A')),
        _ => Err(StoreError::InvalidFormat(format!(
            "invalid hex character `{}`",
            char::from(b)
        ))),
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&sha256_bytes(data))
}

/// RFC 2104 HMAC-SHA256.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = sha256_bytes(key);
        k_block[..32].copy_from_slice(&hashed);
    } else {
        k_block[..key.len()].copy_from_slice(key);
    }
    let mut i_pad = [0x36u8; 64];
    let mut o_pad = [0x5cu8; 64];
    for i in 0..64 {
        i_pad[i] ^= k_block[i];
        o_pad[i] ^= k_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(&i_pad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(&o_pad);
    outer.update(&inner_hash);
    outer.finalize()
}

#[cfg(test)]
pub fn hmac_sha256_hex(key: &[u8], data: &[u8]) -> String {
    hex_encode(&hmac_sha256(key, data))
}

/// Constant-time slice comparison without early exit.
pub fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("store I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("store index parse/format error: {0}")]
    InvalidFormat(String),
    #[error("store index signature missing or untrusted: {0}")]
    UntrustedSignature(String),
    #[error("mod `{0}` not found in store index")]
    ModNotFound(String),
    #[error("unsafe mod id or path `{0}`: {1}")]
    UnsafePath(String, &'static str),
    #[error("incompatible ABI version `{required}` (host is `{host}`)")]
    IncompatibleAbi { required: String, host: String },
    #[error("artifact integrity check failed for `{mod_id}`: {reason}")]
    IntegrityFailed { mod_id: String, reason: String },
    #[error("installed mod validation failed: {0}")]
    ValidationFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreSignature {
    pub algorithm: String,
    pub key_id: String,
    pub signature_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreModEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: String,
    pub source_path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub abi_version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub authors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreIndex {
    pub schema_version: u32,
    #[serde(default)]
    pub generated_unix_sec: u64,
    pub mods: Vec<StoreModEntry>,
    #[serde(default)]
    pub signature: Option<StoreSignature>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrustedKeysFile {
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
}

impl TrustedKeysFile {
    pub fn load_from_path(path: &Path) -> Result<BTreeMap<String, Vec<u8>>, StoreError> {
        let raw = fs::read_to_string(path)?;
        let parsed: Self = toml::from_str(&raw)
            .map_err(|e| StoreError::InvalidFormat(format!("invalid trusted_keys.toml: {e}")))?;
        let mut out = BTreeMap::new();
        for (k, hex_v) in parsed.keys {
            out.insert(k, hex_decode(&hex_v)?);
        }
        Ok(out)
    }
}

impl StoreIndex {
    pub fn load_from_path(path: &Path) -> Result<Self, StoreError> {
        let meta = fs::metadata(path)?;
        if meta.len() > MAX_INDEX_BYTES {
            return Err(StoreError::InvalidFormat(format!(
                "mods.toml exceeds max allowed size ({MAX_INDEX_BYTES} bytes)"
            )));
        }
        let raw = fs::read_to_string(path)?;
        let idx: Self = toml::from_str(&raw)
            .map_err(|e| StoreError::InvalidFormat(format!("invalid mods.toml: {e}")))?;
        if idx.schema_version != 1 {
            return Err(StoreError::InvalidFormat(format!(
                "unsupported store schema_version {}",
                idx.schema_version
            )));
        }
        Ok(idx)
    }

    pub fn canonical_signing_payload(&self) -> String {
        let mut entries: Vec<&StoreModEntry> = self.mods.iter().collect();
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        let mut out = format!("schema={}\n", self.schema_version);
        for m in entries {
            out.push_str(&format!(
                "mod|{}|{}|{}|{}|{}|{}|{}\n",
                m.id, m.version, m.kind, m.source_path, m.sha256, m.size_bytes, m.abi_version
            ));
        }
        out
    }

    #[cfg(test)]
    pub fn sign_hmac_sha256(&mut self, key_id: impl Into<String>, secret_key: &[u8]) {
        let payload = self.canonical_signing_payload();
        let sig_hex = hmac_sha256_hex(secret_key, payload.as_bytes());
        self.signature = Some(StoreSignature {
            algorithm: "hmac-sha256".into(),
            key_id: key_id.into(),
            signature_hex: sig_hex,
        });
    }

    pub fn verify_signature(&self, trusted_keys: &BTreeMap<String, Vec<u8>>) -> Result<(), StoreError> {
        let Some(sig) = &self.signature else {
            return Err(StoreError::UntrustedSignature(
                "index contains no [signature] block".into(),
            ));
        };
        if !sig.algorithm.eq_ignore_ascii_case("hmac-sha256") {
            return Err(StoreError::UntrustedSignature(format!(
                "unsupported signature algorithm `{}`",
                sig.algorithm
            )));
        }
        let Some(key) = trusted_keys.get(&sig.key_id) else {
            return Err(StoreError::UntrustedSignature(format!(
                "unknown key_id `{}`",
                sig.key_id
            )));
        };
        let actual_bytes = hex_decode(&sig.signature_hex)?;
        let expected_bytes = hmac_sha256(key, self.canonical_signing_payload().as_bytes());
        if !ct_eq_bytes(&actual_bytes, &expected_bytes) {
            return Err(StoreError::UntrustedSignature(
                "HMAC-SHA256 digest mismatch".into(),
            ));
        }
        Ok(())
    }
}

pub fn validate_mod_id(id: &str) -> Result<(), StoreError> {
    if id.is_empty()
        || !id.contains('.')
        || id.contains("..")
        || id.starts_with('.')
        || id.ends_with('.')
        || !id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-' || c == '_')
    {
        return Err(StoreError::UnsafePath(
            id.to_string(),
            "mod id must be dot-namespaced lowercase ASCII without traversal",
        ));
    }
    Ok(())
}

pub fn validate_rel_path(rel: &str) -> Result<PathBuf, StoreError> {
    if rel.is_empty() || rel.contains('\0') {
        return Err(StoreError::UnsafePath(rel.to_string(), "empty or NUL path"));
    }
    if rel.starts_with('/') || rel.starts_with('\\') {
        return Err(StoreError::UnsafePath(
            rel.to_string(),
            "absolute path disallowed",
        ));
    }
    let normalized = rel.replace('\\', "/");
    if normalized.as_bytes().get(1) == Some(&b':') {
        return Err(StoreError::UnsafePath(
            rel.to_string(),
            "drive prefix disallowed",
        ));
    }
    let mut out = PathBuf::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(StoreError::UnsafePath(
                rel.to_string(),
                "invalid or traversing path segment",
            ));
        }
        let p = Path::new(seg);
        match p.components().next() {
            Some(Component::Normal(_)) if p.components().count() == 1 => out.push(seg),
            _ => {
                return Err(StoreError::UnsafePath(
                    rel.to_string(),
                    "disallowed path component",
                ));
            }
        }
    }
    Ok(out)
}

pub fn check_abi_compatible(required_raw: &str) -> Result<(), StoreError> {
    let host = format!("{ABI_MAJOR}.{ABI_MINOR}.0");
    let parts: Vec<&str> = required_raw.trim().split('.').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return Err(StoreError::IncompatibleAbi {
            required: required_raw.to_string(),
            host,
        });
    }
    let req_maj: u16 = parts[0].parse().map_err(|_| StoreError::IncompatibleAbi {
        required: required_raw.to_string(),
        host: host.clone(),
    })?;
    let req_min: u16 = parts[1].parse().map_err(|_| StoreError::IncompatibleAbi {
        required: required_raw.to_string(),
        host: host.clone(),
    })?;
    if req_maj != ABI_MAJOR || req_min > ABI_MINOR {
        return Err(StoreError::IncompatibleAbi {
            required: required_raw.to_string(),
            host,
        });
    }
    Ok(())
}

fn collect_sorted_files(root: &Path, cur: &Path, out: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(cur)?.filter_map(|e| e.ok().map(|x| x.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_sorted_files(root, &p, out)?;
        } else if p.is_file() {
            let rel = p
                .strip_prefix(root)
                .map_err(io::Error::other)?
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, p));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(())
}

/// Compute deterministic `(sha256_hex, total_bytes)` for either a single file or a directory tree.
pub fn compute_artifact_digest_and_size(path: &Path) -> io::Result<(String, u64)> {
    if path.is_file() {
        let mut f = fs::File::open(path)?;
        let len = f.metadata()?.len();
        if len > MAX_MOD_INSTALL_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "artifact exceeds max allowed byte size",
            ));
        }
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        return Ok((sha256_hex(&buf), len));
    }
    if !path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("artifact `{}` does not exist", path.display()),
        ));
    }
    let mut files = Vec::new();
    collect_sorted_files(path, path, &mut files)?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    for (rel, full) in files {
        let data = fs::read(&full)?;
        let flen = data.len() as u64;
        total = total.saturating_add(flen);
        if total > MAX_MOD_INSTALL_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "directory artifact exceeds max allowed byte size",
            ));
        }
        hasher.update(b"FILE\0");
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(&flen.to_le_bytes());
        hasher.update(&data);
    }
    Ok((hex_encode(&hasher.finalize()), total))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            copy_dir_recursive(&p, &target)?;
        } else if p.is_file() {
            fs::copy(&p, &target)?;
        }
    }
    Ok(())
}

/// Summary returned upon a verified store installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    pub mod_id: String,
    pub version: String,
    pub kind: String,
    pub installed_path: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
    pub verified_signature: bool,
}

/// Verify index signature, ABI compatibility, size, and SHA-256 integrity, then install into `<game_root>/Backlot/`.
pub fn install_mod_from_store(
    index_path: &Path,
    trusted_keys: &BTreeMap<String, Vec<u8>>,
    game_root: &Path,
    mod_id: &str,
    allow_unsigned: bool,
) -> Result<InstallOutcome, StoreError> {
    validate_mod_id(mod_id)?;
    let index = StoreIndex::load_from_path(index_path)?;
    let verified_signature = if allow_unsigned {
        index.verify_signature(trusted_keys).is_ok()
    } else {
        index.verify_signature(trusted_keys)?;
        true
    };

    let entry = index
        .mods
        .iter()
        .find(|m| m.id == mod_id)
        .ok_or_else(|| StoreError::ModNotFound(mod_id.to_string()))?;
    check_abi_compatible(&entry.abi_version)?;
    let rel_src = validate_rel_path(&entry.source_path)?;

    let index_base = index_path.parent().unwrap_or_else(|| Path::new("."));
    let candidate = index_base.join(&rel_src);
    let source_path = if candidate.exists() {
        candidate
    } else if index_base.file_name().is_some_and(|n| n == "store") {
        index_base
            .parent()
            .map(|p| p.join(&rel_src))
            .unwrap_or(candidate)
    } else {
        candidate
    };
    if !source_path.exists() {
        return Err(StoreError::IntegrityFailed {
            mod_id: entry.id.clone(),
            reason: format!("missing source artifact `{}`", source_path.display()),
        });
    }

    let (actual_sha, actual_size) = compute_artifact_digest_and_size(&source_path)?;
    if actual_size != entry.size_bytes {
        return Err(StoreError::IntegrityFailed {
            mod_id: entry.id.clone(),
            reason: format!(
                "size mismatch: index={}, actual={actual_size}",
                entry.size_bytes
            ),
        });
    }
    if !ct_eq_bytes(
        actual_sha.to_ascii_lowercase().as_bytes(),
        entry.sha256.trim().to_ascii_lowercase().as_bytes(),
    ) {
        return Err(StoreError::IntegrityFailed {
            mod_id: entry.id.clone(),
            reason: format!("sha256 mismatch: index={}, actual={actual_sha}", entry.sha256),
        });
    }

    let target_root = match entry.kind.as_str() {
        "pack" => game_root.join("Backlot/packs").join(&entry.id),
        "plugin" => game_root.join("Backlot/plugins").join(&entry.id),
        other => {
            return Err(StoreError::InvalidFormat(format!(
                "unsupported mod kind `{other}` (expected `pack` or `plugin`)"
            )));
        }
    };

    if target_root.exists() {
        fs::remove_dir_all(&target_root)?;
    }
    if source_path.is_dir() {
        copy_dir_recursive(&source_path, &target_root)?;
    } else {
        fs::create_dir_all(&target_root)?;
        let fname = source_path.file_name().ok_or_else(|| {
            StoreError::UnsafePath(entry.source_path.clone(), "missing file name")
        })?;
        fs::copy(&source_path, target_root.join(fname))?;
    }

    match entry.kind.as_str() {
        "pack" => {
            let manifest_path = target_root.join("manifest.toml");
            let raw = fs::read_to_string(&manifest_path)
                .map_err(|e| StoreError::ValidationFailed(format!("missing manifest.toml: {e}")))?;
            let manifest = parse_manifest_toml(&raw)
                .map_err(|e| StoreError::ValidationFailed(e.to_string()))?;
            let errs: Vec<String> = lint_manifest(&manifest)
                .into_iter()
                .filter(|i| i.severity == LintSeverity::Error)
                .map(|i| format!("[{}] {}", i.code, i.message))
                .collect();
            if !errs.is_empty() {
                let _ = fs::remove_dir_all(&target_root);
                return Err(StoreError::ValidationFailed(errs.join("; ")));
            }
        }
        "plugin" => {
            let plugin_toml = target_root.join("plugin.toml");
            if plugin_toml.is_file() {
                if let Err(e) = load_plugin_manifest_bounded(&plugin_toml) {
                    let _ = fs::remove_dir_all(&target_root);
                    return Err(StoreError::ValidationFailed(e.to_string()));
                }
            }
        }
        _ => {}
    }

    Ok(InstallOutcome {
        mod_id: entry.id.clone(),
        version: entry.version.clone(),
        kind: entry.kind.clone(),
        installed_path: target_root,
        sha256: actual_sha,
        size_bytes: actual_size,
        verified_signature,
    })
}

pub fn cmd_install(args: &[String], format: OutputFormat) -> std::process::ExitCode {
    let mut report = DiagnosticReport::new("install");
    let pos = crate::positional_args(args, &["--index", "--trust-keys", "--game-root", "--format"]);
    let Some(mod_id) = pos.first() else {
        report.push(Diagnostic {
            code: "E0960".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli install <mod_id> [--index store/mods.toml] [--trust-keys store/trusted_keys.toml] [--game-root <dir>] [--allow-unsigned]".into(),
            hint: Some("Try `backlot-cli install acme.grappling-core --game-root <GAME_DIR>`.".into()),
        });
        println!("{}", report.render(format));
        return std::process::ExitCode::FAILURE;
    };

    let index_path = PathBuf::from(crate::flag_value(args, "--index").unwrap_or("store/mods.toml"));
    let trust_path = PathBuf::from(
        crate::flag_value(args, "--trust-keys").unwrap_or("store/trusted_keys.toml"),
    );
    let game_root = PathBuf::from(crate::flag_value(args, "--game-root").unwrap_or("."));
    let allow_unsigned = args.iter().any(|a| a == "--allow-unsigned");

    let trusted_keys = if trust_path.is_file() {
        match TrustedKeysFile::load_from_path(&trust_path) {
            Ok(k) => k,
            Err(err) => {
                report.push(Diagnostic {
                    code: "E0961".into(),
                    severity: Severity::Error,
                    path: Some(trust_path.display().to_string()),
                    field: None,
                    message: err.to_string(),
                    hint: None,
                });
                println!("{}", report.render(format));
                return std::process::ExitCode::FAILURE;
            }
        }
    } else {
        BTreeMap::new()
    };

    match install_mod_from_store(&index_path, &trusted_keys, &game_root, mod_id, allow_unsigned) {
        Ok(outcome) => {
            report.push(Diagnostic {
                code: "I0960".into(),
                severity: Severity::Info,
                path: Some(outcome.installed_path.display().to_string()),
                field: Some(outcome.mod_id.clone()),
                message: format!(
                    "installed {} `{}` v{} ({} bytes, sha256={}, sig_verified={})",
                    outcome.kind,
                    outcome.mod_id,
                    outcome.version,
                    outcome.size_bytes,
                    outcome.sha256,
                    outcome.verified_signature
                ),
                hint: None,
            });
            println!("{}", report.render(format));
            std::process::ExitCode::SUCCESS
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E0962".into(),
                severity: Severity::Error,
                path: Some(index_path.display().to_string()),
                field: Some(mod_id.clone()),
                message: err.to_string(),
                hint: None,
            });
            println!("{}", report.render(format));
            std::process::ExitCode::FAILURE
        }
    }
}

/// Remove an installed pack or plugin directory cleanly from `<game_root>/Backlot/`.
pub fn uninstall_mod(game_root: &Path, mod_id: &str) -> Result<Vec<PathBuf>, StoreError> {
    validate_mod_id(mod_id)?;
    let mut removed = Vec::new();
    for subdir in ["Backlot/packs", "Backlot/plugins"] {
        let candidate = game_root.join(subdir).join(mod_id);
        if candidate.exists() {
            fs::remove_dir_all(&candidate)?;
            removed.push(candidate);
        }
    }
    if removed.is_empty() {
        return Err(StoreError::ModNotFound(mod_id.to_string()));
    }
    Ok(removed)
}

pub fn cmd_uninstall(
    mod_id: &str,
    game_root: &Path,
    format: OutputFormat,
) -> std::process::ExitCode {
    let mut report = DiagnosticReport::new("uninstall");
    match uninstall_mod(game_root, mod_id) {
        Ok(paths) => {
            for p in paths {
                report.push(Diagnostic {
                    code: "I0963".into(),
                    severity: Severity::Info,
                    path: Some(p.display().to_string()),
                    field: Some(mod_id.to_string()),
                    message: format!("uninstalled `{mod_id}` from {}", p.display()),
                    hint: None,
                });
            }
            println!("{}", report.render(format));
            std::process::ExitCode::SUCCESS
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E0963".into(),
                severity: Severity::Error,
                path: Some(game_root.display().to_string()),
                field: Some(mod_id.to_string()),
                message: err.to_string(),
                hint: Some("Check installed IDs under `Backlot/packs/` or `Backlot/plugins/`.".into()),
            });
            println!("{}", report.render(format));
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_and_hmac_match_nist_and_rfc_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // RFC 4231 test case 2 ("Jefe" / "what do ya want for nothing?")
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    fn copy_tree_lf_normalized(src: &Path, dst: &Path) -> io::Result<()> {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let p = entry.path();
            let target = dst.join(entry.file_name());
            if p.is_dir() {
                copy_tree_lf_normalized(&p, &target)?;
            } else if p.is_file() {
                let bytes = fs::read(&p)?;
                let out = match std::str::from_utf8(&bytes) {
                    Ok(text) if text.contains("\r\n") => text.replace("\r\n", "\n").into_bytes(),
                    _ => bytes,
                };
                fs::write(&target, out)?;
            }
        }
        Ok(())
    }

    #[test]
    fn signed_store_install_validates_signature_sha_size_abi_and_repo_index() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let repo_index = repo_root.join("store/mods.toml");
        let repo_keys = repo_root.join("store/trusted_keys.toml");
        if repo_index.is_file() && repo_keys.is_file() {
            let keys = TrustedKeysFile::load_from_path(&repo_keys).expect("load repo trusted_keys");
            let idx = StoreIndex::load_from_path(&repo_index).expect("load repo store/mods.toml");
            idx.verify_signature(&keys)
                .expect("repo store/mods.toml must carry valid signature");

            let repo_tmp = std::env::temp_dir().join(format!(
                "backlot_store_repo_inst_{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&repo_tmp);
            let game_tmp = repo_tmp.join("game");

            // Keep production SHA-256 & byte-size verification 100% strict: if a Windows working
            // tree checked out `templates/sample-anim-pack` with CRLF before `.gitattributes`
            // renormalization, stage an LF-canonical mirror in temp while validating against the
            // exact unmodified signed `store/mods.toml` digests.
            let sample_manifest = repo_root.join("templates/sample-anim-pack/manifest.toml");
            let has_crlf_checkout = fs::read(&sample_manifest)
                .map(|b| b.windows(2).any(|w| w == b"\r\n"))
                .unwrap_or(false);
            let install_index = if has_crlf_checkout {
                let stage_root = repo_tmp.join("lf_stage");
                fs::create_dir_all(stage_root.join("store")).unwrap();
                fs::copy(&repo_index, stage_root.join("store/mods.toml")).unwrap();
                copy_tree_lf_normalized(
                    &repo_root.join("templates/sample-anim-pack"),
                    &stage_root.join("templates/sample-anim-pack"),
                )
                .unwrap();
                stage_root.join("store/mods.toml")
            } else {
                repo_index.clone()
            };

            let out = install_mod_from_store(
                &install_index,
                &keys,
                &game_tmp,
                "acme.grappling-core",
                false,
            )
            .expect("install repo template pack cleanly");
            assert!(out.verified_signature);
            assert!(out.installed_path.join("manifest.toml").is_file());
            let _ = fs::remove_dir_all(&repo_tmp);
        }

        let dir = std::env::temp_dir().join(format!("backlot_store_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store_dir = dir.join("store");
        let pack_src = store_dir.join("packs/acme.demo");
        let game_root = dir.join("game");
        fs::create_dir_all(&pack_src).unwrap();
        fs::write(
            pack_src.join("manifest.toml"),
            include_str!("../../../templates/sample-anim-pack/manifest.toml"),
        )
        .unwrap();

        let (sha, size) = compute_artifact_digest_and_size(&pack_src).unwrap();
        let key = b"backlot-test-signing-key-2026";
        let mut keys = BTreeMap::new();
        keys.insert("dev-1".to_string(), key.to_vec());

        let mut index = StoreIndex {
            schema_version: 1,
            generated_unix_sec: 1,
            mods: vec![StoreModEntry {
                id: "acme.grappling-core".into(),
                name: "Demo Pack".into(),
                version: "1.0.0".into(),
                kind: "pack".into(),
                source_path: "packs/acme.demo".into(),
                sha256: sha.clone(),
                size_bytes: size,
                abi_version: "0.9.0".into(),
                description: "Demo".into(),
                authors: vec!["Tests".into()],
            }],
            signature: None,
        };
        index.sign_hmac_sha256("dev-1", key);
        let idx_path = store_dir.join("mods.toml");
        fs::write(&idx_path, toml::to_string_pretty(&index).unwrap()).unwrap();

        // Happy install.
        let ok = install_mod_from_store(&idx_path, &keys, &game_root, "acme.grappling-core", false)
            .expect("install succeeds");
        assert!(ok.verified_signature);
        assert!(game_root
            .join("Backlot/packs/acme.grappling-core/manifest.toml")
            .is_file());

        // Traversal id rejected.
        assert!(matches!(
            install_mod_from_store(&idx_path, &keys, &game_root, "../evil.mod", false),
            Err(StoreError::UnsafePath(_, _))
        ));

        // Bad signature rejected.
        let mut wrong_keys = BTreeMap::new();
        wrong_keys.insert("dev-1".to_string(), b"wrong-key".to_vec());
        assert!(matches!(
            install_mod_from_store(&idx_path, &wrong_keys, &game_root, "acme.grappling-core", false),
            Err(StoreError::UntrustedSignature(_))
        ));

        // Size & sha256 tampering rejected even if re-signed cleanly.
        let mut bad_sha = index.clone();
        bad_sha.mods[0].sha256 = "0".repeat(64);
        bad_sha.sign_hmac_sha256("dev-1", key);
        let bad_sha_path = store_dir.join("bad_sha.toml");
        fs::write(&bad_sha_path, toml::to_string_pretty(&bad_sha).unwrap()).unwrap();
        assert!(matches!(
            install_mod_from_store(&bad_sha_path, &keys, &game_root, "acme.grappling-core", false),
            Err(StoreError::IntegrityFailed { .. })
        ));

        // Incompatible ABI rejected cleanly.
        let mut bad_abi = index;
        bad_abi.mods[0].abi_version = "0.99.0".into();
        bad_abi.sign_hmac_sha256("dev-1", key);
        let bad_abi_path = store_dir.join("bad_abi.toml");
        fs::write(&bad_abi_path, toml::to_string_pretty(&bad_abi).unwrap()).unwrap();
        assert!(matches!(
            install_mod_from_store(&bad_abi_path, &keys, &game_root, "acme.grappling-core", false),
            Err(StoreError::IncompatibleAbi { .. })
        ));

        // Clean uninstall removes installed pack, returns NotFound on 2nd attempt, and blocks traversal.
        let removed = uninstall_mod(&game_root, "acme.grappling-core").expect("uninstall pack");
        assert_eq!(removed.len(), 1);
        assert!(!game_root.join("Backlot/packs/acme.grappling-core").exists());
        assert!(matches!(
            uninstall_mod(&game_root, "acme.grappling-core"),
            Err(StoreError::ModNotFound(_))
        ));
        assert!(matches!(
            uninstall_mod(&game_root, "../escape"),
            Err(StoreError::UnsafePath(_, _))
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
