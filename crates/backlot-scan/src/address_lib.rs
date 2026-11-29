use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const ADDRESS_LIB_MAGIC: &[u8; 4] = b"BLAL";
pub const CROSSMAP_MAGIC: &[u8; 4] = b"BLCM";
pub const ADDRESS_LIB_VERSION: u32 = 1;
pub const MAX_ADDRESS_LIB_ENTRIES: usize = 500_000;
const MAX_STRING_BYTES: usize = 4096;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AddressLibError {
    #[error("invalid binary magic header")]
    InvalidMagic,
    #[error("unsupported binary format version {0}")]
    UnsupportedVersion(u32),
    #[error("binary checksum mismatch")]
    ChecksumMismatch,
    #[error("unexpected end of binary buffer")]
    Truncated,
    #[error("entry count {0} exceeds maximum {MAX_ADDRESS_LIB_ENTRIES}")]
    TooManyEntries(usize),
    #[error("string length {0} exceeds maximum {MAX_STRING_BYTES}")]
    StringTooLong(usize),
    #[error("invalid UTF-8 string in binary header")]
    InvalidUtf8,
    #[error("build mismatch: expected `{expected}`, got `{actual}`")]
    BuildMismatch { expected: String, actual: String },
    #[error("parse error on line {line}: {reason}")]
    ParseLine { line: usize, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressLibHeader {
    pub game_id: String,
    pub build_version: String,
    pub pe_timestamp: u32,
    pub module_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressLib {
    pub header: AddressLibHeader,
    pub entries: BTreeMap<u64, u64>,
    #[serde(default)]
    pub names: BTreeMap<String, u64>,
}

impl AddressLib {
    pub fn new(header: AddressLibHeader) -> Self {
        Self {
            header,
            entries: BTreeMap::new(),
            names: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, id: u64, rva: u64, name: Option<String>) {
        self.entries.insert(id, rva);
        if let Some(n) = name.filter(|s| !s.is_empty()) {
            self.names.insert(n, id);
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &BTreeMap<u64, u64> {
        &self.entries
    }

    pub fn resolve_rva(&self, id: u64) -> Option<u64> {
        self.entries.get(&id).copied()
    }

    pub fn resolve_va(&self, image_base: u64, id: u64) -> Option<u64> {
        self.resolve_rva(id).and_then(|rva| image_base.checked_add(rva))
    }

    pub fn resolve_id_by_name(&self, name: &str) -> Option<u64> {
        self.names.get(name).copied()
    }

    pub fn resolve_rva_by_name(&self, name: &str) -> Option<u64> {
        self.resolve_id_by_name(name)
            .and_then(|id| self.resolve_rva(id))
    }

    pub fn verify_build(
        &self,
        expected_game_id: &str,
        pe_timestamp: u32,
    ) -> Result<(), AddressLibError> {
        if self.header.game_id != expected_game_id {
            return Err(AddressLibError::BuildMismatch {
                expected: expected_game_id.to_string(),
                actual: self.header.game_id.clone(),
            });
        }
        if self.header.pe_timestamp != 0 && pe_timestamp != 0 && self.header.pe_timestamp != pe_timestamp {
            return Err(AddressLibError::BuildMismatch {
                expected: format!("0x{pe_timestamp:08x}"),
                actual: format!("0x{:08x}", self.header.pe_timestamp),
            });
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.entries.len() * 16);
        out.extend_from_slice(ADDRESS_LIB_MAGIC);
        out.extend_from_slice(&ADDRESS_LIB_VERSION.to_le_bytes());
        write_str(&mut out, &self.header.game_id);
        write_str(&mut out, &self.header.build_version);
        out.extend_from_slice(&self.header.pe_timestamp.to_le_bytes());
        write_str(&mut out, &self.header.module_name);
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (&id, &rva) in &self.entries {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&rva.to_le_bytes());
        }
        out.extend_from_slice(&(self.names.len() as u32).to_le_bytes());
        for (name, &id) in &self.names {
            write_str(&mut out, name);
            out.extend_from_slice(&id.to_le_bytes());
        }
        let csum = fnv1a_64(&out);
        out.extend_from_slice(&csum.to_le_bytes());
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, AddressLibError> {
        if bytes.len() < 16 {
            return Err(AddressLibError::Truncated);
        }
        let (body, csum_bytes) = bytes.split_at(bytes.len() - 8);
        let expected_csum = u64::from_le_bytes(csum_bytes.try_into().map_err(|_| AddressLibError::Truncated)?);
        if fnv1a_64(body) != expected_csum {
            return Err(AddressLibError::ChecksumMismatch);
        }

        let mut cur = ByteCursor::new(body);
        if cur.read_bytes(4)? != ADDRESS_LIB_MAGIC {
            return Err(AddressLibError::InvalidMagic);
        }
        let version = cur.read_u32()?;
        if version != ADDRESS_LIB_VERSION {
            return Err(AddressLibError::UnsupportedVersion(version));
        }
        let game_id = cur.read_str()?;
        let build_version = cur.read_str()?;
        let pe_timestamp = cur.read_u32()?;
        let module_name = cur.read_str()?;
        let entry_count = cur.read_u32()? as usize;
        if entry_count > MAX_ADDRESS_LIB_ENTRIES {
            return Err(AddressLibError::TooManyEntries(entry_count));
        }
        let mut entries = BTreeMap::new();
        for _ in 0..entry_count {
            let id = cur.read_u64()?;
            let rva = cur.read_u64()?;
            entries.insert(id, rva);
        }
        let name_count = cur.read_u32()? as usize;
        if name_count > MAX_ADDRESS_LIB_ENTRIES {
            return Err(AddressLibError::TooManyEntries(name_count));
        }
        let mut names = BTreeMap::new();
        for _ in 0..name_count {
            let name = cur.read_str()?;
            let id = cur.read_u64()?;
            names.insert(name, id);
        }
        Ok(Self {
            header: AddressLibHeader {
                game_id,
                build_version,
                pe_timestamp,
                module_name,
            },
            entries,
            names,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeCrossmap {
    pub game_id: String,
    pub build_version: String,
    pub entries: BTreeMap<u64, u64>,
}

impl NativeCrossmap {
    pub fn new(game_id: impl Into<String>, build_version: impl Into<String>) -> Self {
        Self {
            game_id: game_id.into(),
            build_version: build_version.into(),
            entries: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, canonical_hash: u64, current_hash: u64) {
        self.entries.insert(canonical_hash, current_hash);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &BTreeMap<u64, u64> {
        &self.entries
    }

    pub fn translate(&self, canonical_hash: u64) -> Option<u64> {
        self.entries.get(&canonical_hash).copied()
    }

    pub fn reverse_lookup(&self, current_hash: u64) -> Option<u64> {
        self.entries
            .iter()
            .find_map(|(&canon, &cur)| if cur == current_hash { Some(canon) } else { None })
    }

    pub fn from_text(
        game_id: impl Into<String>,
        build_version: impl Into<String>,
        text: &str,
    ) -> Result<Self, AddressLibError> {
        let mut map = Self::new(game_id, build_version);
        for (idx, raw_line) in text.lines().enumerate() {
            let line = raw_line
                .split('#')
                .next()
                .unwrap_or("")
                .split("//")
                .next()
                .unwrap_or("")
                .trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line
                .split(|c: char| c == ',' || c.is_ascii_whitespace())
                .filter(|s| !s.is_empty())
                .collect();
            if parts.len() != 2 {
                return Err(AddressLibError::ParseLine {
                    line: idx + 1,
                    reason: format!("expected 2 hashes, found {}", parts.len()),
                });
            }
            let canon = parse_u64_hex_or_dec(parts[0]).ok_or_else(|| AddressLibError::ParseLine {
                line: idx + 1,
                reason: format!("invalid canonical hash `{}`", parts[0]),
            })?;
            let current =
                parse_u64_hex_or_dec(parts[1]).ok_or_else(|| AddressLibError::ParseLine {
                    line: idx + 1,
                    reason: format!("invalid current hash `{}`", parts[1]),
                })?;
            map.insert(canon, current);
        }
        Ok(map)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + self.entries.len() * 16);
        out.extend_from_slice(CROSSMAP_MAGIC);
        out.extend_from_slice(&ADDRESS_LIB_VERSION.to_le_bytes());
        write_str(&mut out, &self.game_id);
        write_str(&mut out, &self.build_version);
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (&canon, &cur) in &self.entries {
            out.extend_from_slice(&canon.to_le_bytes());
            out.extend_from_slice(&cur.to_le_bytes());
        }
        let csum = fnv1a_64(&out);
        out.extend_from_slice(&csum.to_le_bytes());
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, AddressLibError> {
        if bytes.len() < 16 {
            return Err(AddressLibError::Truncated);
        }
        let (body, csum_bytes) = bytes.split_at(bytes.len() - 8);
        let expected_csum = u64::from_le_bytes(csum_bytes.try_into().map_err(|_| AddressLibError::Truncated)?);
        if fnv1a_64(body) != expected_csum {
            return Err(AddressLibError::ChecksumMismatch);
        }

        let mut cur = ByteCursor::new(body);
        if cur.read_bytes(4)? != CROSSMAP_MAGIC {
            return Err(AddressLibError::InvalidMagic);
        }
        let version = cur.read_u32()?;
        if version != ADDRESS_LIB_VERSION {
            return Err(AddressLibError::UnsupportedVersion(version));
        }
        let game_id = cur.read_str()?;
        let build_version = cur.read_str()?;
        let count = cur.read_u32()? as usize;
        if count > MAX_ADDRESS_LIB_ENTRIES {
            return Err(AddressLibError::TooManyEntries(count));
        }
        let mut entries = BTreeMap::new();
        for _ in 0..count {
            let canon = cur.read_u64()?;
            let mapped = cur.read_u64()?;
            entries.insert(canon, mapped);
        }
        Ok(Self {
            game_id,
            build_version,
            entries,
        })
    }
}

fn parse_u64_hex_or_dec(s: &str) -> Option<u64> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u64>().ok()
    }
}

fn write_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    let len = bytes.len().min(MAX_STRING_BYTES);
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(&bytes[..len]);
}

struct ByteCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> ByteCursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], AddressLibError> {
        let end = self.pos.checked_add(n).ok_or(AddressLibError::Truncated)?;
        if end > self.bytes.len() {
            return Err(AddressLibError::Truncated);
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u32(&mut self) -> Result<u32, AddressLibError> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes(b.try_into().map_err(|_| AddressLibError::Truncated)?))
    }

    fn read_u64(&mut self) -> Result<u64, AddressLibError> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes(b.try_into().map_err(|_| AddressLibError::Truncated)?))
    }

    fn read_str(&mut self) -> Result<String, AddressLibError> {
        let len = self.read_u32()? as usize;
        if len > MAX_STRING_BYTES {
            return Err(AddressLibError::StringTooLong(len));
        }
        let b = self.read_bytes(len)?;
        std::str::from_utf8(b)
            .map(str::to_owned)
            .map_err(|_| AddressLibError::InvalidUtf8)
    }
}

const fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    h
}
