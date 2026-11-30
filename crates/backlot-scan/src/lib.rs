//! Update-resilient Windows PE header parser and IDA-style AoB signature scanner
//! with uniqueness enforcement, fallback chains, RIP-relative resolution, and
//! PE timestamp offset caching. Fully testable offline against byte slices.

pub mod address_lib;
pub mod discovery;
pub mod memory;
pub mod pe;
pub mod rtti;

use std::collections::BTreeMap;

pub use address_lib::{
    AddressLib, AddressLibError, AddressLibHeader, NativeCrossmap, ADDRESS_LIB_MAGIC,
    ADDRESS_LIB_VERSION, CROSSMAP_MAGIC, MAX_ADDRESS_LIB_ENTRIES,
};
pub use discovery::{
    diff_struct_snapshots, scan_pe_anchors, synthesize_unique_signature, AnchorCatalogSpec,
    AnchorDumpReport, DiscoveryDomain, DomainAnchorReport, StringAnchorHit, StructFieldDiff,
    SynthesizedSignature, DEFAULT_RAGE_ANCHOR_CATALOG,
};

pub use memory::{dump_pe_module, MemoryReader, MemoryRegion, SliceMemoryReader, MAX_PE_DUMP_BYTES};
pub use pe::{
    PeImageView, PeSection, IMAGE_SCN_CNT_CODE, IMAGE_SCN_MEM_EXECUTE, IMAGE_SCN_MEM_READ,
    IMAGE_SCN_MEM_WRITE,
};
pub use rtti::{
    find_all_fast, find_ascii_string_rvas, find_msvc_rtti_vtables,
    find_msvc_rtti_vtables_with_base, find_rip_xrefs, scan_unique_fast, RttiVtableHit, XrefHit,
    XrefKind,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ScanError {
    #[error("invalid AoB pattern syntax: `{0}`")]
    InvalidPattern(String),
    #[error("pattern `{symbol}` not found in image")]
    NotFound { symbol: String },
    #[error("pattern `{symbol}` matched {count} locations (refusing ambiguous offset)")]
    AmbiguousMatch { symbol: String, count: usize },
    #[error("invalid or truncated PE header: {0}")]
    InvalidPe(&'static str),
    #[error("RIP-relative instruction at offset 0x{0:x} out of bounds")]
    Rel32OutOfBounds(usize),
}

/// Parsed IDA-style byte pattern (`None` = wildcard `?` / `??`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AobPattern {
    bytes: Vec<Option<u8>>,
}

impl AobPattern {
    pub fn from_tokens(bytes: Vec<Option<u8>>) -> Self {
        Self { bytes }
    }

    pub fn tokens(&self) -> &[Option<u8>] {
        &self.bytes
    }

    pub fn parse(ida_pattern: &str) -> Result<Self, ScanError> {
        let mut bytes = Vec::new();
        for tok in ida_pattern.split_whitespace() {
            if tok == "?" || tok == "??" {
                bytes.push(None);
            } else if tok.len() == 2 {
                let val = u8::from_str_radix(tok, 16)
                    .map_err(|_| ScanError::InvalidPattern(ida_pattern.into()))?;
                bytes.push(Some(val));
            } else {
                return Err(ScanError::InvalidPattern(ida_pattern.into()));
            }
        }
        if bytes.is_empty() {
            return Err(ScanError::InvalidPattern(ida_pattern.into()));
        }
        Ok(Self { bytes })
    }

    /// Find all offsets where this pattern matches inside `haystack`.
    pub fn find_all(&self, haystack: &[u8]) -> Vec<usize> {
        let pat_len = self.bytes.len();
        if pat_len == 0 || pat_len > haystack.len() {
            return Vec::new();
        }
        let mut matches = Vec::new();
        'outer: for start in 0..=(haystack.len() - pat_len) {
            for (i, expected) in self.bytes.iter().enumerate() {
                if let Some(b) = expected {
                    if haystack[start + i] != *b {
                        continue 'outer;
                    }
                }
            }
            matches.push(start);
        }
        matches
    }

    /// Require an exact unique match (refuse ambiguous matches, never guess).
    /// Stops scanning immediately once a second match is found.
    pub fn scan_unique(&self, symbol: &str, haystack: &[u8]) -> Result<usize, ScanError> {
        let pat_len = self.bytes.len();
        if pat_len == 0 || pat_len > haystack.len() {
            return Err(ScanError::NotFound {
                symbol: symbol.into(),
            });
        }
        let mut first_hit = None;
        'outer: for start in 0..=(haystack.len() - pat_len) {
            for (i, expected) in self.bytes.iter().enumerate() {
                if let Some(b) = expected {
                    if haystack[start + i] != *b {
                        continue 'outer;
                    }
                }
            }
            if first_hit.is_none() {
                first_hit = Some(start);
            } else {
                return Err(ScanError::AmbiguousMatch {
                    symbol: symbol.into(),
                    count: 2,
                });
            }
        }
        first_hit.ok_or_else(|| ScanError::NotFound {
            symbol: symbol.into(),
        })
    }
}

/// Ordered AoB fallback chain for a single RAGE symbol so minor Rockstar patches
/// can match secondary signatures cleanly.
#[derive(Debug, Clone)]
pub struct SignatureChain {
    pub symbol: &'static str,
    pub patterns: &'static [&'static str],
}

impl SignatureChain {
    pub fn resolve(&self, haystack: &[u8]) -> Result<usize, ScanError> {
        let mut last_err = ScanError::NotFound {
            symbol: self.symbol.into(),
        };
        for &pat_str in self.patterns {
            let pat = AobPattern::parse(pat_str)?;
            match pat.scan_unique(self.symbol, haystack) {
                Ok(off) => return Ok(off),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }
}

/// Resolve an x86-64 RIP-relative 32-bit displacement (`instr_offset + instr_len + rel32`).
pub fn resolve_rel32(
    haystack: &[u8],
    instr_offset: usize,
    disp_offset_in_instr: usize,
    instr_len: usize,
) -> Result<usize, ScanError> {
    let disp_end_in_instr = disp_offset_in_instr
        .checked_add(4)
        .ok_or(ScanError::Rel32OutOfBounds(instr_offset))?;
    if disp_end_in_instr > instr_len {
        return Err(ScanError::Rel32OutOfBounds(instr_offset));
    }
    let disp_start = instr_offset
        .checked_add(disp_offset_in_instr)
        .ok_or(ScanError::Rel32OutOfBounds(instr_offset))?;
    let disp_end = disp_start
        .checked_add(4)
        .ok_or(ScanError::Rel32OutOfBounds(instr_offset))?;
    let next_rip_usize = instr_offset
        .checked_add(instr_len)
        .ok_or(ScanError::Rel32OutOfBounds(instr_offset))?;
    if disp_end > haystack.len() || next_rip_usize > haystack.len() {
        return Err(ScanError::Rel32OutOfBounds(instr_offset));
    }
    let disp = i32::from_le_bytes([
        haystack[disp_start],
        haystack[disp_start + 1],
        haystack[disp_start + 2],
        haystack[disp_start + 3],
    ]);
    let target = next_rip_usize
        .checked_add_signed(disp as isize)
        .ok_or(ScanError::Rel32OutOfBounds(instr_offset))?;
    if target >= haystack.len() {
        return Err(ScanError::Rel32OutOfBounds(instr_offset));
    }
    Ok(target)
}

/// Minimal PE identity extracted from DOS + NT COFF/Optional headers for cache invalidation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PeIdentity {
    pub time_date_stamp: u32,
    pub size_of_image: u32,
}

/// Parse `TimeDateStamp` and `SizeOfImage` from a PE32+ executable byte slice.
pub fn parse_pe_identity(image: &[u8]) -> Result<PeIdentity, ScanError> {
    if image.len() < 0x40 || &image[0..2] != b"MZ" {
        return Err(ScanError::InvalidPe("missing MZ header"));
    }
    let e_lfanew = u32::from_le_bytes([image[0x3c], image[0x3d], image[0x3e], image[0x3f]]) as usize;
    let coff = e_lfanew
        .checked_add(4)
        .ok_or(ScanError::InvalidPe("e_lfanew overflow"))?;
    let opt = coff
        .checked_add(20)
        .ok_or(ScanError::InvalidPe("COFF header overflow"))?;
    let opt_min_end = opt
        .checked_add(0x3c)
        .ok_or(ScanError::InvalidPe("optional header overflow"))?;
    if opt_min_end > image.len() {
        return Err(ScanError::InvalidPe("truncated NT headers"));
    }
    if &image[e_lfanew..coff] != b"PE\0\0" {
        return Err(ScanError::InvalidPe("missing PE\\0\\0 signature"));
    }
    let size_of_optional_header = u16::from_le_bytes([image[coff + 16], image[coff + 17]]) as usize;
    if size_of_optional_header < 0x3c {
        return Err(ScanError::InvalidPe("SizeOfOptionalHeader too small"));
    }
    let magic = u16::from_le_bytes([image[opt], image[opt + 1]]);
    if magic != 0x020b {
        return Err(ScanError::InvalidPe("not a PE32+ image (Magic != 0x20b)"));
    }
    let time_date_stamp =
        u32::from_le_bytes([image[coff + 4], image[coff + 5], image[coff + 6], image[coff + 7]]);
    let size_of_image = u32::from_le_bytes([
        image[opt + 0x38],
        image[opt + 0x39],
        image[opt + 0x3a],
        image[opt + 0x3b],
    ]);
    Ok(PeIdentity {
        time_date_stamp,
        size_of_image,
    })
}

/// Version-keyed symbol offset cache invalidated automatically on game updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OffsetCache {
    pub identity: PeIdentity,
    pub offsets: BTreeMap<String, usize>,
}

impl OffsetCache {
    pub fn new(identity: PeIdentity) -> Self {
        Self {
            identity,
            offsets: BTreeMap::new(),
        }
    }

    pub fn is_valid_for(&self, live: PeIdentity) -> bool {
        self.identity == live
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_pe(timestamp: u32, size_of_image: u32, code_payload: &[u8]) -> Vec<u8> {
        let mut img = vec![0u8; 0x200 + code_payload.len()];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x80..0x84].copy_from_slice(b"PE\0\0");
        img[0x84 + 4..0x84 + 8].copy_from_slice(&timestamp.to_le_bytes());
        img[0x84 + 16..0x84 + 18].copy_from_slice(&0x00F0u16.to_le_bytes());
        img[0x84 + 20..0x84 + 22].copy_from_slice(&0x020Bu16.to_le_bytes());
        img[0x84 + 20 + 0x38..0x84 + 20 + 0x3c].copy_from_slice(&size_of_image.to_le_bytes());
        img[0x200..0x200 + code_payload.len()].copy_from_slice(code_payload);
        img
    }

    #[test]
    fn pe_identity_and_cache_invalidation_work_offline() {
        let pe = build_synthetic_pe(0x691A_0001, 0x0400_0000, &[0x90; 16]);
        let id = parse_pe_identity(&pe).unwrap();
        assert_eq!(id.time_date_stamp, 0x691A_0001);
        assert_eq!(id.size_of_image, 0x0400_0000);

        let cache = OffsetCache::new(id);
        assert!(cache.is_valid_for(id));
        assert!(!cache.is_valid_for(PeIdentity {
            time_date_stamp: 0x691A_0002,
            ..id
        }));
    }

    #[test]
    fn aob_fallback_chain_refuses_ambiguity_and_resolves_rel32() {
        // Contains duplicate pattern `AA BB` (ambiguous) and unique `48 8B 05 10 00 00 00` (rel32 +0x10).
        let mut payload = vec![0x90; 64];
        payload[0..2].copy_from_slice(&[0xAA, 0xBB]);
        payload[4..6].copy_from_slice(&[0xAA, 0xBB]);
        payload[10..17].copy_from_slice(&[0x48, 0x8B, 0x05, 0x10, 0x00, 0x00, 0x00]);
        let pe = build_synthetic_pe(1, 0x1000, &payload);

        let ambiguous = AobPattern::parse("AA BB").unwrap();
        assert!(matches!(
            ambiguous.scan_unique("dup", &pe),
            Err(ScanError::AmbiguousMatch { count: 2, .. })
        ));

        let chain = SignatureChain {
            symbol: "g_script_thread",
            patterns: &["DE AD BE EF", "48 8B 05 ? ? ? ?"],
        };
        let off = chain.resolve(&pe).unwrap();
        assert_eq!(off, 0x200 + 10);
        let target = resolve_rel32(&pe, off, 3, 7).unwrap();
        assert_eq!(target, off + 7 + 0x10);
    }

    #[test]
    fn pe_sections_xrefs_rtti_vtable_and_memory_dump_work_offline() {
        // Build a synthetic mapped PE32+ image (0x4000 bytes) with .text (0x1000..0x2000) and .rdata (0x2000..0x3000).
        let image_base: u64 = 0x0000_7FF7_0000_0000;
        let mut img = vec![0u8; 0x4000];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x80..0x84].copy_from_slice(b"PE\0\0");
        // NumberOfSections = 2, TimeDateStamp, SizeOfOptionalHeader = 0xF0
        img[0x84 + 2..0x84 + 4].copy_from_slice(&2u16.to_le_bytes());
        img[0x84 + 4..0x84 + 8].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        img[0x84 + 16..0x84 + 18].copy_from_slice(&0x00F0u16.to_le_bytes());

        let opt = 0x84 + 20;
        img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
        img[opt + 16..opt + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[opt + 24..opt + 32].copy_from_slice(&image_base.to_le_bytes());
        img[opt + 0x38..opt + 0x3c].copy_from_slice(&0x4000u32.to_le_bytes());
        img[opt + 0x3c..opt + 0x40].copy_from_slice(&0x400u32.to_le_bytes());

        // Section 0: .text
        let sec0 = opt + 0xF0;
        img[sec0..sec0 + 5].copy_from_slice(b".text");
        img[sec0 + 8..sec0 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 12..sec0 + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 16..sec0 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 20..sec0 + 24].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 36..sec0 + 40].copy_from_slice(&(IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ).to_le_bytes());

        // Section 1: .rdata
        let sec1 = sec0 + 40;
        img[sec1..sec1 + 6].copy_from_slice(b".rdata");
        img[sec1 + 8..sec1 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec1 + 12..sec1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 16..sec1 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec1 + 20..sec1 + 24].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 36..sec1 + 40].copy_from_slice(&IMAGE_SCN_MEM_READ.to_le_bytes());

        // Place string at .rdata + 0x10 (RVA 0x2010)
        img[0x2010..0x201E].copy_from_slice(b"rage_ped_pool\0");
        // Place LEA rax, [rip + disp32] at RVA 0x1020 targeting 0x2010 (next_rip = 0x1027 -> disp = 0x2010 - 0x1027 = 0x0FE9)
        img[0x1020..0x1023].copy_from_slice(&[0x48, 0x8D, 0x05]);
        img[0x1023..0x1027].copy_from_slice(&0x0FE9i32.to_le_bytes());
        // Place CALL rel32 at RVA 0x1040 targeting 0x1100 (next_rip = 0x1045 -> disp = 0xBB)
        img[0x1040] = 0xE8;
        img[0x1041..0x1045].copy_from_slice(&0x00BBi32.to_le_bytes());

        // Place MSVC TypeDescriptor at RVA 0x2100 (name at 0x2110: ".?AVCPed@@\0")
        img[0x2110..0x211B].copy_from_slice(b".?AVCPed@@\0");
        // Place RTTICompleteObjectLocator at RVA 0x2200
        img[0x2200..0x2204].copy_from_slice(&1u32.to_le_bytes()); // signature = 1
        img[0x220C..0x2210].copy_from_slice(&0x2100u32.to_le_bytes()); // pTypeDescriptor
        img[0x2214..0x2218].copy_from_slice(&0x2200u32.to_le_bytes()); // pSelf
        // Place vtable meta ptr at RVA 0x2300, method[0] at 0x2308 -> 0x1100
        img[0x2300..0x2308].copy_from_slice(&(image_base + 0x2200).to_le_bytes());
        img[0x2308..0x2310].copy_from_slice(&(image_base + 0x1100).to_le_bytes());

        let reader = SliceMemoryReader {
            base_addr: image_base,
            bytes: &img,
        };
        let dumped = dump_pe_module(&reader, image_base).unwrap();
        assert_eq!(dumped.len(), 0x4000);

        let pe = PeImageView::parse(&dumped, true).unwrap();
        assert_eq!(pe.sections.len(), 2);
        assert!(pe.section_by_name(".text").unwrap().is_executable());

        let str_rvas = find_ascii_string_rvas(&pe, "rage_ped_pool");
        assert_eq!(str_rvas, vec![0x2010]);
        let xrefs = find_rip_xrefs(&pe, 0x2010);
        assert_eq!(
            xrefs,
            vec![XrefHit {
                instr_rva: 0x1020,
                target_rva: 0x2010,
                kind: XrefKind::Lea,
            }]
        );
        let call_xrefs = find_rip_xrefs(&pe, 0x1100);
        assert_eq!(
            call_xrefs,
            vec![XrefHit {
                instr_rva: 0x1040,
                target_rva: 0x1100,
                kind: XrefKind::Call,
            }]
        );

        let vtables = find_msvc_rtti_vtables(&pe, "CPed", 8);
        assert_eq!(vtables.len(), 1);
        assert_eq!(vtables[0].type_name, ".?AVCPed@@");
        assert_eq!(vtables[0].vtable_rva, 0x2308);
        assert_eq!(vtables[0].method_rvas, vec![0x1100]);

        let pat = AobPattern::parse("48 8D 05 ? ? ? ?").unwrap();
        assert_eq!(scan_unique_fast(&pat, "lea_ped", &dumped).unwrap(), 0x1020);
    }

    #[test]
    fn address_lib_binary_json_and_native_crossmap_roundtrip() {
        let mut lib = AddressLib::new(AddressLibHeader {
            game_id: "gta6".into(),
            build_version: "1.0.0.1".into(),
            pe_timestamp: 0x6789_ABCD,
            module_name: "GTA6.exe".into(),
        });
        lib.insert(1001, 0x12_3450, Some("rage_ped_pool".into()));
        lib.insert(1002, 0x45_6780, None);
        assert_eq!(lib.resolve_va(0x7FF6_0000_0000, 1001), Some(0x7FF6_0012_3450));
        assert_eq!(lib.resolve_rva_by_name("rage_ped_pool"), Some(0x12_3450));
        assert!(lib.verify_build("gta6", 0x6789_ABCD).is_ok());
        assert!(matches!(
            lib.verify_build("rdr2_testbed", 0x6789_ABCD),
            Err(AddressLibError::BuildMismatch { .. })
        ));

        let bin = lib.to_bytes();
        let decoded = AddressLib::from_bytes(&bin).unwrap();
        assert_eq!(decoded, lib);

        // Corrupting a byte must fail checksum verification.
        let mut bad = bin.clone();
        bad[10] ^= 0xFF;
        assert_eq!(AddressLib::from_bytes(&bad), Err(AddressLibError::ChecksumMismatch));

        let json = serde_json::to_string(&lib).unwrap();
        let from_json: AddressLib = serde_json::from_str(&json).unwrap();
        assert_eq!(from_json, lib);

        let cm = NativeCrossmap::from_text(
            "rdr2_testbed",
            "1491.50",
            "# canonical, current\n0x4F0E000100000001, 0xAA00000000000001 // PLAYER_PED_ID\n0x4F0E000100000002 0xAA00000000000002\n",
        )
        .unwrap();
        assert_eq!(cm.translate(0x4F0E_0001_0000_0001), Some(0xAA00_0000_0000_0001));
        assert_eq!(cm.reverse_lookup(0xAA00_0000_0000_0002), Some(0x4F0E_0001_0000_0002));
        let cm_bin = cm.to_bytes();
        assert_eq!(NativeCrossmap::from_bytes(&cm_bin).unwrap(), cm);
    }

    fn build_mapped_discovery_pe(preferred_base: u64, runtime_base: u64) -> Vec<u8> {
        let mut img = vec![0u8; 0x4000];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x80..0x84].copy_from_slice(b"PE\0\0");
        img[0x84 + 2..0x84 + 4].copy_from_slice(&2u16.to_le_bytes());
        img[0x84 + 4..0x84 + 8].copy_from_slice(&0x6677_8899u32.to_le_bytes());
        img[0x84 + 16..0x84 + 18].copy_from_slice(&0x00F0u16.to_le_bytes());

        let opt = 0x84 + 20;
        img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
        img[opt + 16..opt + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[opt + 24..opt + 32].copy_from_slice(&preferred_base.to_le_bytes());
        img[opt + 0x38..opt + 0x3c].copy_from_slice(&0x4000u32.to_le_bytes());
        img[opt + 0x3c..opt + 0x40].copy_from_slice(&0x400u32.to_le_bytes());

        let sec0 = opt + 0xF0;
        img[sec0..sec0 + 5].copy_from_slice(b".text");
        img[sec0 + 8..sec0 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 12..sec0 + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 16..sec0 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 20..sec0 + 24].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 36..sec0 + 40].copy_from_slice(
            &(IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ).to_le_bytes(),
        );

        let sec1 = sec0 + 40;
        img[sec1..sec1 + 6].copy_from_slice(b".rdata");
        img[sec1 + 8..sec1 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec1 + 12..sec1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 16..sec1 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec1 + 20..sec1 + 24].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 36..sec1 + 40].copy_from_slice(&IMAGE_SCN_MEM_READ.to_le_bytes());

        // .rdata strings for multiple domains
        img[0x2010..0x201C].copy_from_slice(b"DATABINDING\0");
        img[0x2030..0x203A].copy_from_slice(b"SKEL_ROOT\0");

        // Function at 0x1020:
        //   48 89 5C 24 08       mov [rsp+8], rbx
        //   48 83 EC 20          sub rsp, 20h
        //   48 8D 0D <disp>      lea rcx, [rip + 0x2010]   (instr at 0x1029, next 0x1030 -> disp = 0xFE0)
        //   E8 <disp>            call 0x1200                (instr at 0x1030, next 0x1035 -> disp = 0x1CB)
        //   48 8B 05 <disp>      mov rax, [rip + 0x2030]   (instr at 0x1035, next 0x103C -> disp = 0xFF4)
        //   48 3B 05 <disp>      cmp rax, [rip + 0x2030]   (instr at 0x103C, next 0x1043 -> disp = 0xFED)
        //   C3                   ret
        img[0x1020..0x1029].copy_from_slice(&[0x48, 0x89, 0x5C, 0x24, 0x08, 0x48, 0x83, 0xEC, 0x20]);
        img[0x1029..0x102C].copy_from_slice(&[0x48, 0x8D, 0x0D]);
        img[0x102C..0x1030].copy_from_slice(&0x0FE0i32.to_le_bytes());
        img[0x1030] = 0xE8;
        img[0x1031..0x1035].copy_from_slice(&0x01CBi32.to_le_bytes());
        img[0x1035..0x1038].copy_from_slice(&[0x48, 0x8B, 0x05]);
        img[0x1038..0x103C].copy_from_slice(&0x0FF4i32.to_le_bytes());
        img[0x103C..0x103F].copy_from_slice(&[0x48, 0x3B, 0x05]);
        img[0x103F..0x1043].copy_from_slice(&0x0FEDi32.to_le_bytes());
        img[0x1043] = 0xC3;

        // Non-REX 32-bit MOV eax, [rip + 0x2030] at 0x1050 (next 0x1056 -> disp = 0xFDA)
        img[0x1050..0x1052].copy_from_slice(&[0x8B, 0x05]);
        img[0x1052..0x1056].copy_from_slice(&0x0FDAi32.to_le_bytes());
        // Callee stub at 0x1200
        img[0x1200] = 0xC3;

        // Relocated ASLR RTTI for crSkeleton at runtime_base + ...
        img[0x2110..0x211F].copy_from_slice(b".?AVcrSkeleton\0");
        img[0x2200..0x2204].copy_from_slice(&1u32.to_le_bytes());
        img[0x220C..0x2210].copy_from_slice(&0x2100u32.to_le_bytes());
        img[0x2214..0x2218].copy_from_slice(&0x2200u32.to_le_bytes());
        img[0x2300..0x2308].copy_from_slice(&(runtime_base + 0x2200).to_le_bytes());
        img[0x2308..0x2310].copy_from_slice(&(runtime_base + 0x1020).to_le_bytes());

        img
    }

    #[test]
    fn discovery_rtti_aslr_xrefs_autosig_and_struct_diff_work() {
        let preferred_base = 0x0000_0001_4000_0000;
        let runtime_base = 0x0000_7FF7_5500_0000;
        let img = build_mapped_discovery_pe(preferred_base, runtime_base);
        let pe = PeImageView::parse(&img, true).unwrap();

        // 1. ASLR relocated RTTI works with actual_image_base (and fails with un-relocated pe.image_base).
        assert!(find_msvc_rtti_vtables(&pe, "crSkeleton", 8).is_empty());
        let rtti = find_msvc_rtti_vtables_with_base(&pe, runtime_base, "crSkeleton", 8);
        assert_eq!(rtti.len(), 1);
        assert_eq!(rtti[0].vtable_rva, 0x2308);
        assert_eq!(rtti[0].method_rvas, vec![0x1020]);

        // 2. RIP-relative MOV and CMP xrefs are discovered.
        let xrefs = find_rip_xrefs(&pe, 0x2030);
        assert!(xrefs.iter().any(|x| x.instr_rva == 0x1035 && x.kind == XrefKind::Mov));
        assert!(xrefs.iter().any(|x| x.instr_rva == 0x103C && x.kind == XrefKind::Cmp));
        assert!(xrefs.iter().any(|x| x.instr_rva == 0x1050 && x.kind == XrefKind::Mov));

        // 3. Auto-sig produces a unique signature and preserves wildcarding on RIP-rel32 when reached.
        let sig = synthesize_unique_signature(&pe, 0x1029, "ui_db_xref", 64).unwrap();
        assert!(sig.wildcard_count >= 4, "expected rel32 wildcards in {sig:?}");
        let parsed = AobPattern::parse(&sig.ida_pattern).unwrap();
        assert_eq!(scan_unique_fast(&parsed, "ui_db_xref", &img[0x1000..0x2000]).unwrap(), 0x29);

        // 4. Multi-domain anchor scan extracts strings, xrefs, 1-hop callees, and RTTI vtables.
        let report = scan_pe_anchors(
            &pe,
            runtime_base,
            &[DiscoveryDomain::Ui, DiscoveryDomain::Animation],
            16,
        );
        assert_eq!(report.domains.len(), 2);
        let ui_domain = &report.domains[0];
        assert_eq!(ui_domain.domain, DiscoveryDomain::Ui);
        assert!(ui_domain
            .string_hits
            .iter()
            .any(|h| h.query == "DATABINDING" && h.one_hop_callees.contains(&0x1200)));
        let anim_domain = &report.domains[1];
        assert_eq!(anim_domain.rtti_vtables.len(), 1);

        // 5. Struct field diff detects changed u32 flags, pointers, and floats.
        let mut before = vec![0u8; 24];
        let mut after = vec![0u8; 24];
        before[4..8].copy_from_slice(&100.0f32.to_le_bytes());
        after[4..8].copy_from_slice(&50.0f32.to_le_bytes());
        before[8..16].copy_from_slice(&0x0000_7FF7_0000_1000u64.to_le_bytes());
        after[8..16].copy_from_slice(&0x0000_7FF7_0000_2000u64.to_le_bytes());
        let diffs = diff_struct_snapshots(&before, &after, 0x100);
        assert_eq!(diffs.len(), 2);
        assert_eq!(diffs[0].offset, 0x104);
        assert_eq!(diffs[0].size, 4);
        assert_eq!(diffs[0].before_f32, Some(100.0));
        assert_eq!(diffs[0].after_f32, Some(50.0));
        assert_eq!(diffs[1].offset, 0x108);
        assert_eq!(diffs[1].size, 8);
        assert_eq!(diffs[1].after_u64, 0x0000_7FF7_0000_2000);
    }
}
