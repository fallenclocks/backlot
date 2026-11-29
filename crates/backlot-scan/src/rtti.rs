use crate::{pe::PeImageView, AobPattern, ScanError};

/// Fast anchor-byte accelerated AoB scan (100% safe Rust).
pub fn find_all_fast(pattern: &AobPattern, haystack: &[u8]) -> Vec<usize> {
    let pat = pattern.tokens();
    let pat_len = pat.len();
    if pat_len == 0 || pat_len > haystack.len() {
        return Vec::new();
    }
    let Some((anchor_idx, anchor_byte)) = pat
        .iter()
        .enumerate()
        .find_map(|(i, b)| b.map(|byte| (i, byte)))
    else {
        return pattern.find_all(haystack);
    };

    let mut out = Vec::new();
    let max_start = haystack.len() - pat_len;
    let mut pos = 0usize;
    while pos <= max_start {
        let search_slice = &haystack[pos + anchor_idx..=max_start + anchor_idx];
        let Some(rel_hit) = search_slice.iter().position(|&b| b == anchor_byte) else {
            break;
        };
        let start = pos + rel_hit;
        if pat
            .iter()
            .enumerate()
            .all(|(i, exp)| exp.is_none_or(|b| haystack[start + i] == b))
        {
            out.push(start);
        }
        pos = start + 1;
    }
    out
}

pub fn scan_unique_fast(
    pattern: &AobPattern,
    symbol: &str,
    haystack: &[u8],
) -> Result<usize, ScanError> {
    let hits = find_all_fast(pattern, haystack);
    match hits.len() {
        0 => Err(ScanError::NotFound {
            symbol: symbol.into(),
        }),
        1 => Ok(hits[0]),
        count => Err(ScanError::AmbiguousMatch {
            symbol: symbol.into(),
            count,
        }),
    }
}

/// Scan readable sections (`.rdata`, `.data`, etc.) for UTF-8/ASCII string occurrences, returning their RVAs.
pub fn find_ascii_string_rvas(pe: &PeImageView<'_>, needle: &str) -> Vec<u32> {
    if needle.is_empty() {
        return Vec::new();
    }
    let needle_bytes = needle.as_bytes();
    let mut rvas = Vec::new();
    for sec in &pe.sections {
        if !sec.is_readable() || sec.is_executable() {
            continue;
        }
        let Some((base_rva, slice)) = pe.section_slice(sec) else {
            continue;
        };
        if needle_bytes.len() > slice.len() {
            continue;
        }
        for (idx, win) in slice.windows(needle_bytes.len()).enumerate() {
            if win == needle_bytes {
                rvas.push(base_rva + idx as u32);
            }
        }
    }
    rvas
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XrefKind {
    Lea,
    Call,
    Jmp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XrefHit {
    pub instr_rva: u32,
    pub target_rva: u32,
    pub kind: XrefKind,
}

/// Scan executable sections for x86-64 RIP-relative `LEA` (`48/4C 8D modrm rel32`), `CALL` (`E8 rel32`),
/// and `JMP` (`E9 rel32`) instructions targeting `target_rva`.
pub fn find_rip_xrefs(pe: &PeImageView<'_>, target_rva: u32) -> Vec<XrefHit> {
    let mut hits = Vec::new();
    for sec in &pe.sections {
        if !sec.is_executable() {
            continue;
        }
        let Some((base_rva, code)) = pe.section_slice(sec) else {
            continue;
        };
        let mut i = 0usize;
        while i < code.len() {
            // CALL rel32 / JMP rel32 (5 bytes)
            if (code[i] == 0xE8 || code[i] == 0xE9) && i + 5 <= code.len() {
                let disp = i32::from_le_bytes([code[i + 1], code[i + 2], code[i + 3], code[i + 4]]);
                let instr_rva = base_rva + i as u32;
                let next_rva = instr_rva.wrapping_add(5);
                if next_rva.wrapping_add_signed(disp) == target_rva {
                    hits.push(XrefHit {
                        instr_rva,
                        target_rva,
                        kind: if code[i] == 0xE8 {
                            XrefKind::Call
                        } else {
                            XrefKind::Jmp
                        },
                    });
                }
            }
            // REX.W (0x48 or 0x4C) + 0x8D (LEA) + ModRM (mod=00, rm=101 => (modrm & 0xC7) == 0x05) + rel32 (7 bytes)
            if i + 7 <= code.len()
                && (code[i] == 0x48 || code[i] == 0x4C)
                && code[i + 1] == 0x8D
                && (code[i + 2] & 0xC7) == 0x05
            {
                let disp = i32::from_le_bytes([code[i + 3], code[i + 4], code[i + 5], code[i + 6]]);
                let instr_rva = base_rva + i as u32;
                let next_rva = instr_rva.wrapping_add(7);
                if next_rva.wrapping_add_signed(disp) == target_rva {
                    hits.push(XrefHit {
                        instr_rva,
                        target_rva,
                        kind: XrefKind::Lea,
                    });
                }
            }
            i += 1;
        }
    }
    hits
}

/// Discovered x64 MSVC RTTI vtable entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RttiVtableHit {
    pub type_name: String,
    pub type_descriptor_rva: u32,
    pub col_rva: u32,
    pub vtable_rva: u32,
    pub method_rvas: Vec<u32>,
}

/// Locate x64 MSVC `RTTICompleteObjectLocator` records matching `name_substr` and resolve their vtables.
pub fn find_msvc_rtti_vtables(
    pe: &PeImageView<'_>,
    name_substr: &str,
    max_methods: usize,
) -> Vec<RttiVtableHit> {
    let mut results = Vec::new();
    let max_methods = max_methods.min(128);

    // MSVC x64 TypeDescriptor stores mangled name at offset +16 (after vftable ptr + spare ptr).
    let raw_hits = find_ascii_string_rvas(pe, name_substr);
    for str_rva in raw_hits {
        if str_rva < 16 {
            continue;
        }
        // Walk backwards at most 64 bytes to find `.?AV` / `.?AU` prefix of TypeDescriptor.name.
        let mut td_name_rva = None;
        for back in 0..=64u32 {
            let cand = str_rva - back;
            if let Some(off) = pe.rva_to_offset(cand) {
                if off + 4 <= pe.bytes.len()
                    && (&pe.bytes[off..off + 4] == b".?AV" || &pe.bytes[off..off + 4] == b".?AU")
                {
                    td_name_rva = Some(cand);
                    break;
                }
            }
        }
        let Some(name_rva) = td_name_rva else {
            continue;
        };
        let td_rva = name_rva - 16;
        let Some(type_name) = pe.read_cstr_at_rva(name_rva, 192) else {
            continue;
        };

        // Scan readable sections for x64 RTTICompleteObjectLocator:
        // [0..4] signature == 1
        // [12..16] pTypeDescriptor (RVA) == td_rva
        // [20..24] pSelf (RVA) == col_rva
        for sec in &pe.sections {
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
                let sig = u32::from_le_bytes([slice[off], slice[off + 1], slice[off + 2], slice[off + 3]]);
                if sig != 1 {
                    continue;
                }
                let p_td = u32::from_le_bytes([
                    slice[off + 12],
                    slice[off + 13],
                    slice[off + 14],
                    slice[off + 15],
                ]);
                let p_self = u32::from_le_bytes([
                    slice[off + 20],
                    slice[off + 21],
                    slice[off + 22],
                    slice[off + 23],
                ]);
                let col_rva = base_rva + off as u32;
                if p_td != td_rva || p_self != col_rva {
                    continue;
                }

                // Search for pointer `image_base + col_rva` in readable non-exec sections (vtable[-1]).
                let col_va = pe.image_base.wrapping_add(col_rva as u64);
                if let Some(vtable_rva) = find_pointer_rva(pe, col_va).map(|r| r + 8) {
                    let mut method_rvas = Vec::new();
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
                        method_rvas.push(method_rva);
                    }
                    results.push(RttiVtableHit {
                        type_name: type_name.clone(),
                        type_descriptor_rva: td_rva,
                        col_rva,
                        vtable_rva,
                        method_rvas,
                    });
                }
            }
        }
    }
    results
}

fn find_pointer_rva(pe: &PeImageView<'_>, target_va: u64) -> Option<u32> {
    let needle = target_va.to_le_bytes();
    for sec in &pe.sections {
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
            if slice[off..off + 8] == needle {
                return Some(base_rva + off as u32);
            }
        }
    }
    None
}

fn is_rva_executable(pe: &PeImageView<'_>, rva: u32) -> bool {
    pe.sections.iter().any(|s| {
        s.is_executable()
            && rva >= s.virtual_address
            && rva < s.virtual_address.saturating_add(s.mapped_len())
    })
}
