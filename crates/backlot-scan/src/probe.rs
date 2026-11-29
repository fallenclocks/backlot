use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    pe::PeImageView, rtti::scan_unique_fast, AobPattern, MemoryReader, ScanError, SignatureChain,
};

/// Default curated RAGE engine RTTI class substrings used for live read-only module probes.
pub const DEFAULT_RAGE_RTTI_QUERIES: &[&str] = &[
    "crSkeleton",
    "crSkeletonData",
    "CPed",
    "CWanted",
    "scrThread",
    "CEntity",
    "CVehicle",
    "CGameWorld",
    "fwEntity",
];

/// Default curated RAGE engine ASCII string anchors used for live read-only module probes.
pub const DEFAULT_RAGE_STRING_ANCHORS: &[&str] = &[
    "crSkeletonData",
    "scrThread",
    "CPedFactory",
    "CGameWorld",
    "rage::",
];

/// Summary of a single PE section inside a [`ModuleProbeReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleSectionSummary {
    pub name: String,
    pub virtual_address: u32,
    pub virtual_size: u32,
    pub raw_offset: u32,
    pub raw_size: u32,
    pub executable: bool,
    pub readable: bool,
    pub writable: bool,
}

/// Fast (< 0.1 ms) PE header summary read during bootstrap without dumping the full image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleProbeHeader {
    pub module_name: String,
    pub live_image_base: u64,
    pub preferred_image_base: u64,
    pub entry_point_rva: u32,
    pub time_date_stamp: u32,
    pub size_of_image: u32,
    pub size_of_headers: u32,
    pub sections: Vec<ModuleSectionSummary>,
}

/// Discovered x64 MSVC RTTI vtable entry recorded in [`ModuleProbeReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RttiProbeEntry {
    pub type_name: String,
    pub type_descriptor_rva: u32,
    pub col_rva: u32,
    pub vtable_rva: Option<u32>,
    pub method_rvas: Vec<u32>,
}

/// Discovered ASCII string anchor and its `.text` RIP-relative LEA cross-references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StringAnchorEntry {
    pub needle: String,
    pub hit_count: usize,
    pub sample_rvas: Vec<u32>,
    pub lea_xref_rvas: Vec<u32>,
}

/// Outcome of evaluating a [`SignatureChain`] against the module's executable sections.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureProbeEntry {
    pub symbol: String,
    pub status: String,
    pub rva: Option<u32>,
    pub detail: String,
}

/// Structured, read-only live PE probe report written to `logs/module_probe.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleProbeReport {
    pub module_name: String,
    pub live_image_base: u64,
    pub preferred_image_base: u64,
    pub entry_point_rva: u32,
    pub time_date_stamp: u32,
    pub size_of_image: u32,
    pub dumped_bytes: usize,
    pub elapsed_ms: u64,
    pub sections: Vec<ModuleSectionSummary>,
    pub rtti_hits: Vec<RttiProbeEntry>,
    pub string_anchors: Vec<StringAnchorEntry>,
    pub signatures: Vec<SignatureProbeEntry>,
}

fn summarize_sections(pe: &PeImageView<'_>) -> Vec<ModuleSectionSummary> {
    pe.sections
        .iter()
        .map(|s| ModuleSectionSummary {
            name: s.name.clone(),
            virtual_address: s.virtual_address,
            virtual_size: s.virtual_size,
            raw_offset: s.raw_offset,
            raw_size: s.raw_size,
            executable: s.is_executable(),
            readable: s.is_readable(),
            writable: s.is_writable(),
        })
        .collect()
}

/// Read only the first 4 KiB mapped PE headers from `reader` at `live_image_base`.
pub fn probe_pe_header_only(
    reader: &dyn MemoryReader,
    live_image_base: u64,
    module_name: impl Into<String>,
) -> Result<ModuleProbeHeader, ScanError> {
    let mut hdr = vec![0u8; 0x1000];
    if !reader.read_bytes(live_image_base, &mut hdr) {
        return Err(ScanError::InvalidPe("failed to read mapped PE headers"));
    }
    let view = PeImageView::parse(&hdr, true)?;
    Ok(ModuleProbeHeader {
        module_name: module_name.into(),
        live_image_base,
        preferred_image_base: view.image_base,
        entry_point_rva: view.entry_point_rva,
        time_date_stamp: view.time_date_stamp,
        size_of_image: view.size_of_image,
        size_of_headers: view.size_of_headers,
        sections: summarize_sections(&view),
    })
}

/// Build a complete read-only [`ModuleProbeReport`] from an already-parsed [`PeImageView`].
///
/// Uses linear two-pass RTTI scanning and single-pass batched `.text` RIP-relative LEA xref
/// scanning so probing large (~100 MiB+) game binaries completes quickly even in debug builds.
pub fn build_module_probe_report(
    pe: &PeImageView<'_>,
    module_name: impl Into<String>,
    live_image_base: u64,
    rtti_queries: &[&str],
    string_queries: &[&str],
    sig_chains: &[SignatureChain],
    max_rtti_hits: usize,
) -> ModuleProbeReport {
    let t0 = std::time::Instant::now();
    let preferred_image_base = pe.image_base;
    let effective_pe = pe.clone().with_runtime_image_base(live_image_base);
    let effective_base = effective_pe.image_base;

    let sections = summarize_sections(&effective_pe);
    let rtti_hits = scan_rtti_batch(&effective_pe, rtti_queries, max_rtti_hits, 16);
    let string_anchors = scan_string_anchors_batch(&effective_pe, string_queries, 8, 16);
    let signatures = scan_signatures_exec(&effective_pe, sig_chains);

    ModuleProbeReport {
        module_name: module_name.into(),
        live_image_base: effective_base,
        preferred_image_base,
        entry_point_rva: effective_pe.entry_point_rva,
        time_date_stamp: effective_pe.time_date_stamp,
        size_of_image: effective_pe.size_of_image,
        dumped_bytes: effective_pe.bytes.len(),
        elapsed_ms: t0.elapsed().as_millis() as u64,
        sections,
        rtti_hits,
        string_anchors,
        signatures,
    }
}

fn is_rva_executable(pe: &PeImageView<'_>, rva: u32) -> bool {
    pe.sections.iter().any(|s| {
        s.is_executable()
            && rva >= s.virtual_address
            && rva < s.virtual_address.saturating_add(s.mapped_len())
    })
}

fn scan_rtti_batch(
    pe: &PeImageView<'_>,
    queries: &[&str],
    max_hits: usize,
    max_methods: usize,
) -> Vec<RttiProbeEntry> {
    if queries.is_empty() || max_hits == 0 {
        return Vec::new();
    }

    // Pass 1: find x64 RTTICompleteObjectLocator records (signature==1, pSelf==col_rva)
    // whose TypeDescriptor name matches any query substring.
    let mut entries = Vec::new();
    let mut seen_cols = BTreeSet::new();
    let mut col_va_to_idx: BTreeMap<u64, usize> = BTreeMap::new();

    'outer: for sec in &pe.sections {
        if !sec.is_readable() || sec.is_executable() {
            continue;
        }
        let Some((base_rva, slice)) = pe.section_slice(sec) else {
            continue;
        };
        if slice.len() < 24 {
            continue;
        }
        for off in (0..=slice.len() - 24).step_by(4) {
            let sig = u32::from_le_bytes([
                slice[off],
                slice[off + 1],
                slice[off + 2],
                slice[off + 3],
            ]);
            if sig != 1 {
                continue;
            }
            let p_self = u32::from_le_bytes([
                slice[off + 20],
                slice[off + 21],
                slice[off + 22],
                slice[off + 23],
            ]);
            let col_rva = base_rva.wrapping_add(off as u32);
            if p_self != col_rva || !seen_cols.insert(col_rva) {
                continue;
            }
            let p_td = u32::from_le_bytes([
                slice[off + 12],
                slice[off + 13],
                slice[off + 14],
                slice[off + 15],
            ]);
            let Some(name_rva) = p_td.checked_add(16) else {
                continue;
            };
            let Some(type_name) = pe.read_cstr_at_rva(name_rva, 192) else {
                continue;
            };
            if !(type_name.starts_with(".?AV") || type_name.starts_with(".?AU")) {
                continue;
            }
            if !queries.iter().any(|q| !q.is_empty() && type_name.contains(q)) {
                continue;
            }
            let idx = entries.len();
            let col_va = pe.image_base.wrapping_add(col_rva as u64);
            col_va_to_idx.insert(col_va, idx);
            entries.push(RttiProbeEntry {
                type_name,
                type_descriptor_rva: p_td,
                col_rva,
                vtable_rva: None,
                method_rvas: Vec::new(),
            });
            if entries.len() >= max_hits {
                break 'outer;
            }
        }
    }

    if col_va_to_idx.is_empty() {
        return entries;
    }

    // Pass 2: resolve vtable[-1] pointers (`image_base + col_rva`) and executable method slots.
    let mut remaining = col_va_to_idx.len();
    'vtable_scan: for sec in &pe.sections {
        if !sec.is_readable() || sec.is_executable() {
            continue;
        }
        let Some((base_rva, slice)) = pe.section_slice(sec) else {
            continue;
        };
        if slice.len() < 8 {
            continue;
        }
        for off in (0..=slice.len() - 8).step_by(8) {
            let val = u64::from_le_bytes([
                slice[off],
                slice[off + 1],
                slice[off + 2],
                slice[off + 3],
                slice[off + 4],
                slice[off + 5],
                slice[off + 6],
                slice[off + 7],
            ]);
            if let Some(&idx) = col_va_to_idx.get(&val) {
                if entries[idx].vtable_rva.is_some() {
                    continue;
                }
                let vtable_rva = base_rva.wrapping_add(off as u32).wrapping_add(8);
                let mut methods = Vec::new();
                for m in 0..max_methods {
                    let Some(slot_va) = pe.read_u64_at_rva(vtable_rva + (m as u32) * 8) else {
                        break;
                    };
                    if slot_va < pe.image_base {
                        break;
                    }
                    let method_rva = (slot_va - pe.image_base) as u32;
                    if !is_rva_executable(pe, method_rva) {
                        break;
                    }
                    methods.push(method_rva);
                }
                entries[idx].vtable_rva = Some(vtable_rva);
                entries[idx].method_rvas = methods;
                remaining = remaining.saturating_sub(1);
                if remaining == 0 {
                    break 'vtable_scan;
                }
            }
        }
    }

    entries
}

fn scan_string_anchors_batch(
    pe: &PeImageView<'_>,
    queries: &[&str],
    max_sample_rvas: usize,
    max_xrefs_per_anchor: usize,
) -> Vec<StringAnchorEntry> {
    let mut anchors: Vec<StringAnchorEntry> = Vec::with_capacity(queries.len());
    let mut target_rva_to_anchor: BTreeMap<u32, usize> = BTreeMap::new();

    for &needle in queries {
        if needle.is_empty() {
            continue;
        }
        let nb = needle.as_bytes();
        let first_byte = nb[0];
        let mut hit_count = 0usize;
        let mut sample_rvas = Vec::new();
        for sec in &pe.sections {
            if !sec.is_readable() || sec.is_executable() {
                continue;
            }
            let Some((base_rva, slice)) = pe.section_slice(sec) else {
                continue;
            };
            if nb.len() > slice.len() {
                continue;
            }
            let max_start = slice.len() - nb.len();
            let mut pos = 0usize;
            while pos <= max_start {
                let Some(rel) = slice[pos..=max_start].iter().position(|&b| b == first_byte) else {
                    break;
                };
                let start = pos + rel;
                if &slice[start..start + nb.len()] == nb {
                    hit_count += 1;
                    if sample_rvas.len() < max_sample_rvas {
                        sample_rvas.push(base_rva + start as u32);
                    }
                }
                pos = start + 1;
            }
        }
        let idx = anchors.len();
        for &rva in sample_rvas.iter().take(4) {
            target_rva_to_anchor.entry(rva).or_insert(idx);
        }
        anchors.push(StringAnchorEntry {
            needle: needle.to_string(),
            hit_count,
            sample_rvas,
            lea_xref_rvas: Vec::new(),
        });
    }

    if target_rva_to_anchor.is_empty() {
        return anchors;
    }

    // Single pass over executable sections for RIP-relative LEA xrefs targeting sample string RVAs.
    for sec in &pe.sections {
        if !sec.is_executable() {
            continue;
        }
        let Some((base_rva, code)) = pe.section_slice(sec) else {
            continue;
        };
        if code.len() < 7 {
            continue;
        }
        let limit = code.len() - 7;
        for i in 0..=limit {
            let b0 = code[i];
            if (b0 == 0x48 || b0 == 0x4C)
                && code[i + 1] == 0x8D
                && (code[i + 2] & 0xC7) == 0x05
            {
                let disp = i32::from_le_bytes([
                    code[i + 3],
                    code[i + 4],
                    code[i + 5],
                    code[i + 6],
                ]);
                let instr_rva = base_rva.wrapping_add(i as u32);
                let target_rva = instr_rva.wrapping_add(7).wrapping_add_signed(disp);
                if let Some(&idx) = target_rva_to_anchor.get(&target_rva) {
                    if anchors[idx].lea_xref_rvas.len() < max_xrefs_per_anchor {
                        anchors[idx].lea_xref_rvas.push(instr_rva);
                    }
                }
            }
        }
    }

    anchors
}

fn scan_signatures_exec(
    pe: &PeImageView<'_>,
    sig_chains: &[SignatureChain],
) -> Vec<SignatureProbeEntry> {
    let exec_slices: Vec<(u32, &[u8])> = pe
        .sections
        .iter()
        .filter(|s| s.is_executable())
        .filter_map(|s| pe.section_slice(s))
        .collect();

    let mut out = Vec::with_capacity(sig_chains.len());
    for chain in sig_chains {
        if chain.patterns.is_empty() {
            out.push(SignatureProbeEntry {
                symbol: chain.symbol.to_string(),
                status: "empty".into(),
                rva: None,
                detail: "no AoB patterns configured yet".into(),
            });
            continue;
        }

        let mut resolved = None;
        let mut last_status = ("not_found".to_string(), "not found in executable sections".to_string());
        for &pat_str in chain.patterns {
            let pat = match AobPattern::parse(pat_str) {
                Ok(p) => p,
                Err(e) => {
                    last_status = ("invalid".into(), e.to_string());
                    continue;
                }
            };
            let mut section_hits: Vec<u32> = Vec::new();
            let mut ambiguous = false;
            for &(base_rva, slice) in &exec_slices {
                match scan_unique_fast(&pat, chain.symbol, slice) {
                    Ok(off) => section_hits.push(base_rva + off as u32),
                    Err(ScanError::AmbiguousMatch { count, .. }) => {
                        ambiguous = true;
                        last_status = ("ambiguous".into(), format!("matched {count} locations"));
                        break;
                    }
                    Err(ScanError::NotFound { .. }) => {}
                    Err(e) => {
                        last_status = ("error".into(), e.to_string());
                    }
                }
            }
            if !ambiguous && section_hits.len() == 1 {
                resolved = Some(section_hits[0]);
                break;
            } else if !ambiguous && section_hits.len() > 1 {
                last_status = (
                    "ambiguous".into(),
                    format!("matched {} executable sections", section_hits.len()),
                );
            }
        }

        if let Some(rva) = resolved {
            out.push(SignatureProbeEntry {
                symbol: chain.symbol.to_string(),
                status: "resolved".into(),
                rva: Some(rva),
                detail: format!("unique match at RVA 0x{rva:x}"),
            });
        } else {
            out.push(SignatureProbeEntry {
                symbol: chain.symbol.to_string(),
                status: last_status.0,
                rva: None,
                detail: last_status.1,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SliceMemoryReader, IMAGE_SCN_CNT_CODE, IMAGE_SCN_MEM_EXECUTE, IMAGE_SCN_MEM_READ,
    };

    fn build_synthetic_mapped_pe(preferred_base: u64, live_base: u64) -> Vec<u8> {
        let mut img = vec![0u8; 0x3000];
        // DOS + PE headers
        img[0..2].copy_from_slice(b"MZ");
        img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        img[coff + 2..coff + 4].copy_from_slice(&2u16.to_le_bytes()); // 2 sections
        img[coff + 4..coff + 8].copy_from_slice(&0x66AA_BBCCu32.to_le_bytes());
        img[coff + 16..coff + 18].copy_from_slice(&0xF0u16.to_le_bytes());
        let opt = coff + 20;
        img[opt..opt + 2].copy_from_slice(&0x020bu16.to_le_bytes());
        img[opt + 16..opt + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[opt + 24..opt + 32].copy_from_slice(&preferred_base.to_le_bytes());
        img[opt + 0x38..opt + 0x3c].copy_from_slice(&0x3000u32.to_le_bytes());
        img[opt + 0x3c..opt + 0x40].copy_from_slice(&0x400u32.to_le_bytes());

        // Section 0: .text at RVA 0x1000
        let sec0 = opt + 0xF0;
        img[sec0..sec0 + 5].copy_from_slice(b".text");
        img[sec0 + 8..sec0 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 12..sec0 + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 16..sec0 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 20..sec0 + 24].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 36..sec0 + 40].copy_from_slice(
            &(IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ).to_le_bytes(),
        );

        // Section 1: .rdata at RVA 0x2000
        let sec1 = sec0 + 40;
        img[sec1..sec1 + 6].copy_from_slice(b".rdata");
        img[sec1 + 8..sec1 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec1 + 12..sec1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 16..sec1 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec1 + 20..sec1 + 24].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 36..sec1 + 40].copy_from_slice(&IMAGE_SCN_MEM_READ.to_le_bytes());

        // Place unique signature in .text at 0x1020 and LEA rax, [rip+disp] -> 0x2200 at 0x1040.
        img[0x1020..0x1026].copy_from_slice(&[0x48, 0x89, 0x5C, 0x24, 0x08, 0x57]);
        let lea_rva = 0x1040u32;
        let str_rva = 0x2200u32;
        let disp = (str_rva as i32) - ((lea_rva + 7) as i32);
        img[0x1040..0x1043].copy_from_slice(&[0x48, 0x8D, 0x05]);
        img[0x1043..0x1047].copy_from_slice(&disp.to_le_bytes());

        // Place string anchor at 0x2200.
        img[0x2200..0x220e].copy_from_slice(b"crSkeletonData");

        // Place MSVC TypeDescriptor at 0x2100 (name at 0x2110), COL at 0x2140, vtable at 0x2188.
        let td_rva = 0x2100u32;
        let name = b".?AVcrSkeleton@rage@@\0";
        img[0x2110..0x2110 + name.len()].copy_from_slice(name);
        let col_rva = 0x2140u32;
        img[0x2140..0x2144].copy_from_slice(&1u32.to_le_bytes()); // signature = 1
        img[0x214c..0x2150].copy_from_slice(&td_rva.to_le_bytes());
        img[0x2154..0x2158].copy_from_slice(&col_rva.to_le_bytes());

        // Relocated vtable[-1] = live_base + col_rva, vtable[0] = live_base + 0x1020.
        let col_va = live_base + col_rva as u64;
        let method_va = live_base + 0x1020;
        img[0x2180..0x2188].copy_from_slice(&col_va.to_le_bytes());
        img[0x2188..0x2190].copy_from_slice(&method_va.to_le_bytes());

        img
    }

    #[test]
    fn module_probe_resolves_relocated_rtti_string_xrefs_and_signatures() {
        let preferred_base = 0x0000_0001_4000_0000u64;
        let live_base = 0x0000_7FF6_1234_0000u64;
        let img = build_synthetic_mapped_pe(preferred_base, live_base);

        let reader = SliceMemoryReader {
            base_addr: live_base,
            bytes: &img,
        };
        let hdr = probe_pe_header_only(&reader, live_base, "RDR2.exe").unwrap();
        assert_eq!(hdr.live_image_base, live_base);
        assert_eq!(hdr.preferred_image_base, preferred_base);
        assert_eq!(hdr.time_date_stamp, 0x66AA_BBCC);
        assert_eq!(hdr.sections.len(), 2);

        let pe = PeImageView::parse(&img, true).unwrap();
        let chains = [
            SignatureChain {
                symbol: "test_fn",
                patterns: &["48 89 5C 24 ?? 57"],
            },
            SignatureChain {
                symbol: "empty_fn",
                patterns: &[],
            },
        ];
        let report = build_module_probe_report(
            &pe,
            "RDR2.exe",
            live_base,
            &["crSkeleton"],
            &["crSkeletonData"],
            &chains,
            16,
        );
        assert_eq!(report.live_image_base, live_base);
        assert_eq!(report.rtti_hits.len(), 1);
        assert_eq!(report.rtti_hits[0].type_name, ".?AVcrSkeleton@rage@@");
        assert_eq!(report.rtti_hits[0].vtable_rva, Some(0x2188));
        assert_eq!(report.rtti_hits[0].method_rvas, vec![0x1020]);

        assert_eq!(report.string_anchors.len(), 1);
        assert_eq!(report.string_anchors[0].sample_rvas, vec![0x2200]);
        assert_eq!(report.string_anchors[0].lea_xref_rvas, vec![0x1040]);

        assert_eq!(report.signatures.len(), 2);
        assert_eq!(report.signatures[0].status, "resolved");
        assert_eq!(report.signatures[0].rva, Some(0x1020));
        assert_eq!(report.signatures[1].status, "empty");
    }
}
